//! Verifies `retainPrevious` on a real macOS image view: replacing `src`
//! keeps the previous decoded picture on the CALayer while the replacement
//! response is held in flight, swaps once the replacement completes, clears on
//! a load error, and clears immediately when `src` becomes empty.
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};
use objc2_quartz_core::CALayer;

static PORT: AtomicU16 = AtomicU16::new(0);
// 0 = /first.png (immediate 200), 1 = /second.png (held until RELEASE),
// 2 = /broken.png (500), 3 = /third.png (immediate 200), 4 = empty src.
static STEP: AtomicU8 = AtomicU8::new(0);
static LOADS: AtomicUsize = AtomicUsize::new(0);
static ERRORS: AtomicUsize = AtomicUsize::new(0);

/// A 1x1 red PNG.
const PNG: [u8; 70] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0,
    0x1f, 0x00, 0x05, 0x00, 0x01, 0xff, 0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45,
    0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

fn serve(release_second: Arc<AtomicBool>) -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a local port");
    let port = listener.local_addr().unwrap().port();
    let second_requests = Arc::new(AtomicUsize::new(0));
    let counted = second_requests.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let release = release_second.clone();
            let counted = counted.clone();
            std::thread::spawn(move || {
                let mut buffer = [0u8; 4096];
                let n = stream.read(&mut buffer).unwrap_or(0);
                let req = String::from_utf8_lossy(&buffer[..n]);
                let path = req.split_whitespace().nth(1).unwrap_or("/");
                if path == "/broken.png" {
                    let _ = stream.write_all(
                        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    return;
                }
                if path == "/second.png" {
                    counted.fetch_add(1, Ordering::SeqCst);
                    let end = Instant::now() + Duration::from_secs(30);
                    while !release.load(Ordering::SeqCst) && Instant::now() < end {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    PNG.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&PNG);
            });
        }
    });
    (port, second_requests)
}

#[component]
fn Scene() -> impl IntoElement {
    let step = signal(0u8);
    set_interval(Duration::from_millis(5), move || {
        let next = STEP.load(Ordering::SeqCst);
        if step.get_untracked() != next {
            step.set(next);
        }
    });
    view().size_full().child(
        image(move || {
            let port = PORT.load(Ordering::SeqCst);
            match step.get() {
                0 => format!("http://127.0.0.1:{port}/first.png"),
                1 => format!("http://127.0.0.1:{port}/second.png"),
                2 => format!("http://127.0.0.1:{port}/broken.png"),
                3 => format!("http://127.0.0.1:{port}/third.png"),
                _ => String::new(),
            }
        })
        .retain_previous(true)
        .on_load(|_: &nsh_core::Size<DevicePixels>| {
            LOADS.fetch_add(1, Ordering::SeqCst);
        })
        .on_error(|_: &str| {
            ERRORS.fetch_add(1, Ordering::SeqCst);
        })
        .test_id("pic")
        .w(px(64.0))
        .h(px(64.0)),
    )
}

fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|v| v.to_string() == id)
    {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|v| find(&v, id))
}

fn has_contents(layer: &CALayer) -> bool {
    // SAFETY: the main thread owns the layer tree.
    unsafe {
        layer.contents().is_some()
            || layer
                .sublayers()
                .is_some_and(|l| l.iter().any(|l| has_contents(&l)))
    }
}

fn pump_until(seconds: f64, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs_f64(seconds);
    while Instant::now() < end {
        if done() {
            return true;
        }
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
    }
    done()
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    let release_second = Arc::new(AtomicBool::new(false));
    let (port, second_requests) = serve(release_second.clone());
    PORT.store(port, Ordering::SeqCst);
    STEP.store(0, Ordering::SeqCst);
    LOADS.store(0, Ordering::SeqCst);
    ERRORS.store(0, Ordering::SeqCst);

    // SAFETY: main-thread creation; retained until after close.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(120.0, 120.0), NSSize::new(160.0, 160.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the retained window is closed explicitly below.
    unsafe { window.setReleasedWhenClosed(false) };
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (160, 160),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    window.orderFront(None);
    app.load(platform::App::Rust(platform::Root::of::<Scene>()));

    assert!(
        pump_until(5.0, || LOADS.load(Ordering::SeqCst) >= 1),
        "initial image never loaded"
    );
    let picture = find(&app.view(), "pic").expect("the image view");
    assert!(
        picture.layer().is_some_and(|l| has_contents(&l)),
        "initial image has no layer contents"
    );

    // Switch to held /second.png: previous pixels stay on the layer while pending.
    STEP.store(1, Ordering::SeqCst);
    assert!(
        pump_until(5.0, || second_requests.load(Ordering::SeqCst) >= 1),
        "replacement image was never requested"
    );
    pump_until(0.15, || false);
    assert!(
        picture.layer().is_some_and(|l| has_contents(&l)),
        "retainPrevious must keep the previous image while the replacement loads"
    );
    assert_eq!(LOADS.load(Ordering::SeqCst), 1);

    // Release /second.png: replacement completes cleanly.
    release_second.store(true, Ordering::SeqCst);
    assert!(
        pump_until(5.0, || LOADS.load(Ordering::SeqCst) >= 2),
        "replacement image never finished loading"
    );
    assert!(picture.layer().is_some_and(|l| has_contents(&l)));

    // Switch to 500 /broken.png: load error clears the retained layer contents.
    STEP.store(2, Ordering::SeqCst);
    assert!(
        pump_until(5.0, || ERRORS.load(Ordering::SeqCst) >= 1),
        "error image never failed"
    );
    assert!(
        !picture.layer().is_some_and(|l| has_contents(&l)),
        "load error must clear the retained image"
    );

    // Load /third.png, then clear src -> layer clears immediately.
    STEP.store(3, Ordering::SeqCst);
    assert!(
        pump_until(5.0, || LOADS.load(Ordering::SeqCst) >= 3),
        "third image never loaded"
    );
    assert!(picture.layer().is_some_and(|l| has_contents(&l)));

    STEP.store(4, Ordering::SeqCst);
    assert!(
        pump_until(5.0, || !picture.layer().is_some_and(|l| has_contents(&l))),
        "clearing src must clear the retained image"
    );

    window.close();
}
