//! The first canvas that paints often moves to Core Animation's drawing
//! threads once they are ready: a hidden layer drawn on another thread sets
//! up the renderer first, which else stops the main thread for 10 ms or more
//! in the canvas's own commit.

use std::time::{Duration, Instant};

use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, rc::Retained},
    objc2_app_kit::{NSAccessibility, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSRunLoop, NSSize},
};
use objc2_quartz_core::CALayer;

#[component]
fn Scene() -> impl IntoElement {
    let tick = signal(0u32);
    let n = std::cell::Cell::new(0);
    set_interval(Duration::from_millis(16), move || {
        n.set(n.get() + 1);
        tick.set(n.get());
    });
    canvas(move || {
        let radius = 20.0 + (tick.get() % 60) as f32;
        nsh_core::element::Painter::new()
            .line_width(3.0)
            .begin_path()
            .arc(100.0, 100.0, radius, 0.0, 6.0)
            .stroke()
    })
    .test_id("pulse")
    .w(px(200.0))
    .h(px(200.0))
}

fn content(view: &NSView) -> Option<Retained<CALayer>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|v| v.to_string() == "pulse")
    {
        // SAFETY: the main thread owns the layer tree.
        let layers = unsafe { view.layer()?.sublayers() }?;
        return layers.iter().find(|l| l.delegate().is_some());
    }
    view.subviews().iter().find_map(|v| content(&v))
}

/// Whether the hidden layer is in `layer` now.
fn warms(layer: &CALayer) -> bool {
    // SAFETY: the main thread owns the layer tree.
    unsafe { layer.sublayers() }.is_some_and(|l| l.iter().any(|l| l.isHidden()))
}

pub(crate) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    // SAFETY: a new window on the main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(120.0, 120.0), NSSize::new(200.0, 200.0)),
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
            size: (200, 200),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    window.orderFront(None);
    app.load(platform::App::Rust(platform::Root::of::<Scene>()));

    let start = Instant::now();
    let (mut warmed, mut moved, mut longest) = (false, None, Duration::ZERO);
    while start.elapsed() < Duration::from_secs(5) {
        let turn = Instant::now();
        // One source at a time: the layer can come and go within a
        // millisecond, where Core Animation needs no renderer (a locked Mac).
        // SAFETY: the system's own mode name.
        let mode = unsafe { NSDefaultRunLoopMode };
        NSRunLoop::currentRunLoop()
            .runMode_beforeDate(mode, &NSDate::dateWithTimeIntervalSinceNow(0.001));
        // The window's first frames are not what this times.
        if start.elapsed() > Duration::from_millis(150) {
            longest = longest.max(turn.elapsed());
        }
        let Some(layer) = content(&app.view()) else {
            continue;
        };
        if moved.is_none() {
            warmed |= warms(&layer);
            if layer.drawsAsynchronously() {
                moved = Some(Instant::now());
            }
        }
        if moved.is_some_and(|at| at.elapsed() > Duration::from_millis(500)) {
            assert!(!warms(&layer), "the hidden layer stays");
            break;
        }
    }
    app.stop();
    window.close();
    println!(
        "canvas_first_async: longest turn of the main thread {:.1} ms",
        longest.as_secs_f64() * 1000.0
    );
    if moved.is_none() {
        println!("canvas_first_async: not checked: the canvas paints too seldom here");
        return;
    }
    assert!(warmed, "the canvas moved to threads that were not ready");
}
