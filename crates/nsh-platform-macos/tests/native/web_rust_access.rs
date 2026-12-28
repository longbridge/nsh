//! A Rust app's web view is held to the `webview` its root declares
//! (`Root::capabilities`), as a TSX app's is to its bundle's: the page
//! captures only what `webview.media` lists, and navigates only within
//! `webview.hosts`. A root that declares nothing navigates anywhere and
//! captures nothing. The page is on `localhost`; the other host is
//! `127.0.0.1`. WebKit's mock devices stand in for the hardware and for the
//! system's own question.
//!
//! `NSH_WEB_RUST_ACCESS_CHECK_ONLY=1` runs it alone.
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_core::{
    access::Capabilities,
    element::{Root, web_view},
    prelude::*,
};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained, runtime::AnyObject, sel},
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};

/// Asks for each device, then goes to the other host.
const PAGE: &str = r#"<!doctype html><script>
const say = (what) => window.nsh.postMessage(what);
(async () => {
  for (const kind of ["video", "audio"]) {
    try { (await navigator.mediaDevices.getUserMedia({ [kind]: true })).getTracks().forEach((t) => t.stop()); say(kind + ": yes"); }
    catch (e) { say(kind + ": " + e.name); }
  }
  location.href = "http://127.0.0.1:PORT/other";
})();
</script>"#;
const OTHER: &str = r#"<!doctype html><script>window.nsh.postMessage("left");</script>"#;

/// The web view has its mock devices: the server answers from then on, as a
/// page keeps the ones it started with.
static MOCKED: AtomicBool = AtomicBool::new(false);
static PORT: OnceLock<u16> = OnceLock::new();
/// What `on_message` and `on_error` heard.
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            // A thread each: WebKit may open a connection it does not use.
            let Ok(mut stream) = stream else { continue };
            std::thread::spawn(move || {
                let mut buffer = [0u8; 4096];
                let read = stream.read(&mut buffer).unwrap_or(0);
                while !MOCKED.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let html = if buffer[..read].starts_with(b"GET /other ") {
                    OTHER.to_owned()
                } else {
                    PAGE.replace("PORT", &port.to_string())
                };
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                         Connection: close\r\n\r\n{html}",
                        html.len()
                    )
                    .as_bytes(),
                );
            });
        }
    });
    port
}

#[component]
fn Page() -> impl IntoElement {
    web_view(format!("http://localhost:{}/", PORT.get().unwrap()))
        .on_message(|message: &str| LOG.lock().unwrap().push(message.to_owned()))
        .on_error(|message: &str| LOG.lock().unwrap().push(message.to_owned()))
        .w(px(300.0))
        .h(px(160.0))
}

fn web_view_in(view: &NSView) -> Option<Retained<NSView>> {
    view.subviews().iter().find_map(|v| {
        if v.class().name().to_bytes().ends_with(b"WKWebView") {
            Some(v)
        } else {
            web_view_in(&v)
        }
    })
}

/// Gives `web` WebKit's own test devices. `navigator.mediaDevices` needs
/// its own switch in a process without a usage description, as this one is.
fn mock_devices(web: &NSView) {
    // SAFETY: WebKit's setters, sent only where they exist.
    unsafe {
        let configuration: Retained<AnyObject> = msg_send![web, configuration];
        let preferences: Retained<AnyObject> = msg_send![&configuration, preferences];
        for setter in [
            sel!(_setMockCaptureDevicesEnabled:),
            sel!(_setMediaDevicesEnabled:),
        ] {
            let knows: bool = msg_send![&preferences, respondsToSelector: setter];
            assert!(knows, "this WebKit has no mock devices");
        }
        let _: () = msg_send![&preferences, _setMockCaptureDevicesEnabled: true];
        let _: () = msg_send![&preferences, _setMediaDevicesEnabled: true];
        // A hidden page's request waits, and under a locked screen every
        // window is hidden.
        if msg_send![web, respondsToSelector: sel!(_setWindowOcclusionDetectionEnabled:)] {
            let _: () = msg_send![web, _setWindowOcclusionDetectionEnabled: false];
        }
    }
}

/// What the page of `root`'s web view could do.
fn heard(mtm: MainThreadMarker, root: Root) -> Vec<String> {
    LOG.lock().unwrap().clear();
    MOCKED.store(false, Ordering::SeqCst);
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
    // SAFETY: as above.
    unsafe { window.setReleasedWhenClosed(false) };
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (360, 240),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    app.load(platform::App::Rust(root));
    window.orderFront(None);
    let pump = |seconds| {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
    };
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if !MOCKED.load(Ordering::SeqCst)
            && let Some(web) = web_view_in(&app.view())
        {
            mock_devices(&web);
            MOCKED.store(true, Ordering::SeqCst);
        }
        let log = LOG.lock().unwrap().clone();
        if log.len() == 3 {
            break;
        }
        assert!(Instant::now() < end, "the page never got that far: {log:?}");
        pump(0.01);
    }
    app.stop();
    window.close();
    pump(0.2);
    LOG.lock().unwrap().clone()
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    PORT.get_or_init(serve);
    let declared = Capabilities::from_json(&serde_json::json!({
        "webview": { "hosts": ["localhost"], "media": ["camera"] }
    }))
    .unwrap();
    let undeclared = heard(mtm, Root::of::<Page>());
    let limited = heard(mtm, Root::of::<Page>().capabilities(declared));
    println!("web_rust_access: undeclared {undeclared:?}, declared {limited:?}");
    assert_eq!(
        undeclared,
        ["video: NotAllowedError", "audio: NotAllowedError", "left"],
        "without a declaration"
    );
    assert_eq!(
        limited,
        [
            "video: yes".to_owned(),
            "audio: NotAllowedError".to_owned(),
            format!(
                "navigation to http://127.0.0.1:{}/other is not granted",
                PORT.get().unwrap()
            ),
        ],
        "camera and localhost declared"
    );
}
