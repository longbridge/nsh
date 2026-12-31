//! What a page's frames reach of the app (#8281, #8282): only the page itself
//! posts to `on_message`, and a frame captures the camera or microphone only
//! when its own origin is one the web view may show. The page is on
//! `localhost`, the third party's frame on `127.0.0.1`: other origins, both
//! secure. WebKit's mock devices stand in for the hardware and for the
//! system's own question.
//!
//! `NSH_WEB_FRAMES_CHECK_ONLY=1` runs it alone.
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_core::{
    access::Capabilities,
    element::{Registry, web_view},
    prelude::*,
};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained, runtime::AnyObject, sel},
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};

/// Posts to the app every way a frame could, then asks for the camera, the
/// microphone and both. Each frame tells the page what it got, which tells
/// the app.
const PROBE: &str = r#"<script>
const who = document.currentScript.parentNode.dataset.who;
try { window.nsh.postMessage("posted " + who); } catch (e) {}
try { window.webkit.messageHandlers.nsh.postMessage("posted " + who); } catch (e) {}
(async () => {
  const got = [];
  for (const wanted of [{ video: true }, { audio: true }, { audio: true, video: true }]) {
    try { (await navigator.mediaDevices.getUserMedia(wanted)).getTracks().forEach((t) => t.stop()); got.push("yes"); }
    catch (e) { got.push(e.name); }
  }
  top.postMessage(who + ": " + got.join(" "), "*");
})();
</script>"#;

/// Mounts [`FramedPage`] from its UI set.
const JS_APP: &str = r#"
import { component, element, insert, prop } from "nsh:rt";
import { mount, nativeModule } from "nsh";
const { FramedPage } = nativeModule("test/web-frames");
function App() {
    const root = element("view");
    prop(root, "style", { flex: 1 });
    insert(root, component(FramedPage, {}));
    return root;
}
mount(App);
"#;

/// How [`FramedPage`] is held: an index of [`CASES`].
static CASE: AtomicUsize = AtomicUsize::new(0);
const CASES: [&str; 3] = ["hosts", "allowNavigation", "granted"];

/// The web view has its mock devices: the server answers from then on, as a
/// page keeps the ones it started with.
static MOCKED: AtomicBool = AtomicBool::new(false);
static PORT: OnceLock<u16> = OnceLock::new();
/// What `on_message` heard.
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn body(who: &str) -> String {
    format!("<!doctype html><body data-who='{who}'>{PROBE}</body>")
}

/// The page with its frames, at `/`; a frame's document anywhere else.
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
                let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
                let html = if request.starts_with("GET /third ") {
                    body("third")
                } else if request.starts_with("GET /own ") {
                    body("own")
                } else {
                    // `srcdoc` in double quotes: the probe's own are escaped.
                    let sandboxed = body("sandboxed").replace('"', "&quot;");
                    let allow = "allow='camera; microphone'";
                    format!(
                        "<!doctype html><body data-who='page'>\
                     <script>addEventListener('message', (e) => window.nsh.postMessage(e.data));</script>\
                     {PROBE}<iframe {allow} src='/own'></iframe>\
                     <iframe {allow} src='http://127.0.0.1:{port}/third'></iframe>\
                     <iframe {allow} sandbox='allow-scripts' srcdoc=\"{sandboxed}\"></iframe></body>"
                    )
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

/// The web view, mounted by [`JS_APP`]: `webview.media` is a bundle's to have.
#[component]
fn FramedPage() -> impl IntoElement {
    let web = web_view(format!("http://localhost:{}/", PORT.get().unwrap()));
    let web = if CASE.load(Ordering::SeqCst) == 1 {
        web.allow_navigation(["localhost"])
    } else {
        web
    };
    web.on_message(|message: &str| LOG.lock().unwrap().push(message.to_owned()))
        .w(px(300.0))
        .h(px(160.0))
}

fn pump(seconds: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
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

/// Gives `web` WebKit's own test devices: false where this WebKit has none.
/// `navigator.mediaDevices` needs its own switch in a process without a
/// usage description, as this one is.
fn mock_devices(web: &NSView) -> bool {
    // SAFETY: WebKit's setters, sent only where they exist.
    unsafe {
        let configuration: Retained<AnyObject> = msg_send![web, configuration];
        let preferences: Retained<AnyObject> = msg_send![&configuration, preferences];
        for setter in [
            sel!(_setMockCaptureDevicesEnabled:),
            sel!(_setMediaDevicesEnabled:),
        ] {
            let knows: bool = msg_send![&preferences, respondsToSelector: setter];
            if !knows {
                return false;
            }
        }
        let _: () = msg_send![&preferences, _setMockCaptureDevicesEnabled: true];
        let _: () = msg_send![&preferences, _setMediaDevicesEnabled: true];
        // A hidden page's request waits, and under a locked screen every
        // window is hidden.
        if msg_send![web, respondsToSelector: sel!(_setWindowOcclusionDetectionEnabled:)] {
            let _: () = msg_send![web, _setWindowOcclusionDetectionEnabled: false];
        }
        true
    }
}

/// What the app heard from the page and its three frames.
fn heard(mtm: MainThreadMarker, case: usize) -> Vec<String> {
    CASE.store(case, Ordering::SeqCst);
    LOG.lock().unwrap().clear();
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
    let hosts: &[&str] = if case == 0 {
        &["localhost"]
    } else {
        &["localhost", "127.0.0.1"]
    };
    let capabilities = serde_json::json!({
        "webview": { "hosts": hosts, "media": ["camera", "microphone"] }
    });
    let mut bundle = platform::Bundle::source(JS_APP.to_owned());
    bundle.policy.declared = Some(Capabilities::from_json(&capabilities).unwrap());
    app.load(bundle.into());
    window.orderFront(None);
    let end = Instant::now() + Duration::from_secs(30);
    MOCKED.store(false, Ordering::SeqCst);
    loop {
        if !MOCKED.load(Ordering::SeqCst)
            && let Some(web) = web_view_in(&app.view())
        {
            assert!(mock_devices(&web), "this WebKit has no mock devices");
            MOCKED.store(true, Ordering::SeqCst);
        }
        let answers = |log: &[String]| log.iter().filter(|l| l.contains(": ")).count();
        if answers(&LOG.lock().unwrap()) == 4 {
            break;
        }
        assert!(
            Instant::now() < end,
            "{}: not every frame answered: {:?}",
            CASES[case],
            LOG.lock().unwrap()
        );
        pump(0.01);
    }
    app.stop();
    window.close();
    pump(0.2);
    let mut log = LOG.lock().unwrap().clone();
    log.sort();
    log
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    PORT.get_or_init(serve);
    // The default set (`nsh/base`'s core part) and this test's.
    let mut set = Registry::ui_set("test/web-frames");
    set.register::<FramedPage>();
    platform::set_ui_sets(vec![
        nsh_base::registry_of([nsh_base::parts::core as nsh_base::parts::Part]),
        set,
    ]);
    let (yes, no) = (
        "yes yes yes",
        "NotAllowedError NotAllowedError NotAllowedError",
    );
    for (case, third) in [no, no, yes].into_iter().enumerate() {
        let log = heard(mtm, case);
        println!("web_frames: {}: {log:?}", CASES[case]);
        assert_eq!(
            log,
            [
                format!("own: {yes}"),
                format!("page: {yes}"),
                // Both ways of the page itself.
                "posted page".to_owned(),
                "posted page".to_owned(),
                format!("sandboxed: {no}"),
                format!("third: {third}"),
            ],
            "{}",
            CASES[case]
        );
    }
    println!("web_frames: only the page posts, and only granted frames capture");
}
