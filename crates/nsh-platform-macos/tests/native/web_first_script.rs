//! A web view's `injected_java_script_before_content` runs before the
//! first document's own scripts (#6735). Each web view here is new and its
//! page reads the marker the script sets as it parses: the first web view
//! of an app made with its own configuration, the ones after it taking the
//! spare `WKWebView` made ahead at an idle moment (an app whose
//! capabilities declare `webview`).
//!
//! `NSH_WEB_FIRST_SCRIPT_CHECK_ONLY=1` runs it alone.
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use nsh_core::{
    access::{Capabilities, HostPattern},
    element::{web_view, web_view_html},
    prelude::*,
};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained, runtime::AnyObject},
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
};

static SHOW: AtomicBool = AtomicBool::new(false);
static URL: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static HTML: AtomicBool = AtomicBool::new(true);

/// Serves [`PAGE`] to every request on a loopback port.
fn serve() -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{PAGE}",
                PAGE.len()
            );
        }
    });
    format!("http://127.0.0.1:{port}/page")
}

/// The page's own script: its title is what it saw of the marker.
const PAGE: &str = "<!doctype html><html><head><script>document.title = 'probe:' + String(window.__probeLoaded);</script></head><body></body></html>";

#[component]
fn Page() -> impl IntoElement {
    let show = signal(false);
    set_interval(Duration::from_millis(2), move || {
        show.set(SHOW.load(Ordering::SeqCst))
    });
    view().flex_1().child(when(
        move || show.get(),
        || {
            let web = if HTML.load(Ordering::SeqCst) {
                web_view_html(PAGE.to_string(), None)
            } else {
                web_view(URL.lock().unwrap().clone())
            };
            web.injected_java_script_before_content("window.__probeLoaded = true;".to_string())
                .w(px(300.0))
                .h(px(160.0))
        },
    ))
}

fn web_view_under(view: &NSView) -> Option<Retained<NSView>> {
    view.subviews().iter().find_map(|v| {
        if v.class().name().to_bytes().ends_with(b"WKWebView") {
            Some(v.clone())
        } else {
            web_view_under(&v)
        }
    })
}

/// The `WKWebView`'s title once the page set it.
fn title(view: &NSView) -> Option<String> {
    let web = web_view_under(view)?;
    // SAFETY: WebKit's documented API on the main thread.
    let title: Option<Retained<NSString>> = unsafe {
        let title: Option<Retained<AnyObject>> = msg_send![&web, title];
        title.map(|t| Retained::cast_unchecked(t))
    };
    let title = title?.to_string();
    title.starts_with("probe:").then_some(title)
}

fn pump(seconds: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
}

/// A JS app that mounts a web view of `url` after `delay` ms.
fn js_app(url: &str, delay: u32) -> String {
    format!(
        r#"
import {{ element, insert, prop }} from "nsh:rt";
import {{ mount, signal }} from "nsh";
const shown = signal(false);
function Web() {{
    const web = element("webview");
    prop(web, "style", {{ width: 300, height: 160 }});
    prop(web, "injectedJavaScriptBeforeContentLoaded", "window.__probeLoaded = true;");
    prop(web, "src", "{url}");
    return web;
}}
function App() {{
    const root = element("view");
    prop(root, "style", {{ flex: 1 }});
    insert(root, () => (shown() ? Web() : null));
    setTimeout(() => shown.set(true), {delay});
    return root;
}}
mount(App);
"#
    )
}

/// What a fresh app mounts its web view with.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// A Rust app's, from an HTML string.
    Html,
    /// A Rust app's, from a server.
    Url,
    /// A JS app's, from a server: an app that declares web views has a
    /// spare `WKWebView` made ahead.
    Js,
}

/// Mounts a new web view after `settle` seconds on a fresh app; what its
/// first document saw of the marker.
fn first_document(mtm: MainThreadMarker, kind: Kind, settle: f64) -> String {
    HTML.store(kind == Kind::Html, Ordering::SeqCst);
    SHOW.store(false, Ordering::SeqCst);
    // SAFETY: created on the main thread and retained until after close.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(360.0, 240.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (360, 240),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    // Declaring web views restricts them and lets the platform make a
    // spare `WKWebView` ahead.
    let mut capabilities = Capabilities::default();
    capabilities.webview = Some(vec![HostPattern::new("127.0.0.1").unwrap()]);
    if kind == Kind::Js {
        let url = URL.lock().unwrap().clone();
        let source = js_app(&url, (settle * 1000.0) as u32);
        let policy = nsh_engine::Policy {
            declared: Some(capabilities),
            ..Default::default()
        };
        app.load(platform::Bundle::source(source).with_policy(policy).into());
    } else {
        let root = platform::Root::of::<Page>().capabilities(capabilities);
        app.load(platform::App::Rust(root));
    }
    window.orderFront(None);
    pump(settle);
    SHOW.store(true, Ordering::SeqCst);
    let end = Instant::now() + Duration::from_secs(15);
    let seen = loop {
        if let Some(title) = title(&app.view()) {
            break title;
        }
        assert!(
            Instant::now() < end,
            "the web view's first document never ran"
        );
        pump(0.01);
    };
    app.stop();
    window.close();
    pump(0.2);
    seen
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    *URL.lock().unwrap() = serve();
    let mut seen = Vec::new();
    // The process warms WebKit once, at idle moments of the first app
    // that declares web views, ending with a spare `WKWebView`: this app's
    // web view, mounted after it, takes it. The others make their own.
    seen.push(("Js, spare".to_string(), first_document(mtm, Kind::Js, 4.0)));
    for kind in [Kind::Js, Kind::Html, Kind::Url] {
        seen.push((format!("{kind:?}, made"), first_document(mtm, kind, 0.3)));
    }
    for (how, title) in &seen {
        println!("web_first_script: {how}: {title}");
    }
    for (how, title) in &seen {
        assert_eq!(
            title, "probe:true",
            "a {how} web view's first document ran before its injected script"
        );
    }
    println!("web_first_script: the injected script runs before the first document");
}
