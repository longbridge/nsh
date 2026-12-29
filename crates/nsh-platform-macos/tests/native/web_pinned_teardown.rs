//! A web view destroyed while its page is pinned by a synchronous script
//! leaves no stranded web content process burning a core (#8931,
//! openBitFun#4394): WebKit's graceful shutdown waits on the pinned main
//! thread, so the macOS backend reaps a surviving WebContent process after
//! its grace. `NSH_WEB_PINNED_TEARDOWN_CHECK_ONLY=1` runs it alone.
use std::sync::atomic::{AtomicBool, Ordering};

use nsh_core::{element::web_view, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained, runtime::AnyObject, sel},
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
};

static SHOW: AtomicBool = AtomicBool::new(true);

/// Loads at once and runs scripts, so the pin starts right away.
const URL: &str = "data:text/html,<title>pin</title><body>pin</body>";
/// A synchronous loop with a side effect per pass: it never yields, and
/// nothing optimizes it away.
const PIN: &str = "while (true) { document.body.textContent.indexOf('obp-pin') }";

#[component]
fn Page() -> impl IntoElement {
    let show = signal(true);
    set_interval(std::time::Duration::from_millis(2), move || {
        show.set(SHOW.load(Ordering::SeqCst))
    });
    view().flex_1().child(when(
        move || show.get(),
        || web_view(URL).w(px(300.0)).h(px(160.0)),
    ))
}

fn web_views(view: Retained<NSView>, out: &mut Vec<Retained<NSView>>) {
    if view.class().name().to_bytes().ends_with(b"WKWebView") {
        out.push(view);
        return;
    }
    for child in view.subviews().iter() {
        web_views(child, out);
    }
}

/// The web content process id of the mounted web view, or `None` until
/// WebKit starts the page's process.
fn page_pid(root: &Retained<NSView>) -> Option<libc::pid_t> {
    let mut found = Vec::new();
    web_views(root.clone(), &mut found);
    let web = found.first()?;
    // SAFETY: WebKit's private accessor on the main thread, sent only where
    // it exists.
    unsafe {
        let responds: bool = msg_send![&**web, respondsToSelector: sel!(_webProcessIdentifier)];
        if !responds {
            return None;
        }
        let pid: libc::pid_t = msg_send![&**web, _webProcessIdentifier];
        if pid > 0 { Some(pid) } else { None }
    }
}

fn pump(seconds: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    SHOW.store(true, Ordering::SeqCst);
    // SAFETY: created on the main thread and retained until after close.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(520.0, 200.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (520, 200),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    app.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.orderFront(None);
    let root = app.view();

    let pid = loop {
        if let Some(pid) = page_pid(&root) {
            break pid;
        }
        pump(0.01);
    };
    // SAFETY: signal 0 only probes liveness; the pid names this page's
    // process.
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "the page's process is up");

    // Pin the page's main thread; the evaluate never completes.
    let mut found = Vec::new();
    web_views(root.clone(), &mut found);
    let web = found.first().unwrap();
    // SAFETY: WebKit's documented API on the main thread.
    unsafe {
        let _: () = msg_send![
            &**web,
            evaluateJavaScript: &*NSString::from_str(PIN),
            completionHandler: std::ptr::null::<AnyObject>()
        ];
    }
    pump(0.3);

    // Destroy the web view; the backend arms its reaper at teardown.
    SHOW.store(false, Ordering::SeqCst);
    for _ in 0..200 {
        let mut gone = Vec::new();
        web_views(root.clone(), &mut gone);
        if gone.is_empty() {
            break;
        }
        pump(0.01);
    }
    // The reaper's grace plus its probe, with margin.
    for _ in 0..14 {
        pump(0.5);
    }
    // SAFETY: the pid named the destroyed page's process.
    assert_ne!(
        unsafe { libc::kill(pid, 0) },
        0,
        "the stranded web content process should be reaped"
    );
    println!("web_pinned_teardown: the stranded web content process is reaped after teardown");
    app.stop();
    window.close();
    pump(0.2);
}
