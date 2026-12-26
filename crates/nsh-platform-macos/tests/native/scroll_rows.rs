//! Plain rows of a scroll view stay layers when a row that needs its view
//! comes in after them, and all layers are in the order of the rows: AppKit
//! puts the layers of child views above them. Rows after the new one become
//! views. The window is ordered in without activating the app.
use std::{
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

use nsh_core::prelude::*;
use nsh_platform_macos as platform;
use platform::{
    objc2::{
        MainThreadMarker, MainThreadOnly, Message,
        rc::{Retained, autoreleasepool},
    },
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
};

/// 1 adds a row at the end, 2 one after the second row too.
static PHASE: AtomicU32 = AtomicU32::new(0);

fn plain(i: usize) -> View {
    view()
        .h(px(20.0))
        .bg(rgb(0x3366cc + i as u32))
        .child(text(format!("Row {i}")))
}

#[component]
fn Rows() -> impl IntoElement {
    let phase = signal(0u32);
    set_interval(Duration::from_millis(5), move || {
        let next = PHASE.load(Ordering::SeqCst);
        if phase.get_untracked() != next {
            phase.set(next);
        }
    });
    scroll()
        .test_id("rows")
        .flex_1()
        .children((0..2).map(plain))
        .child(when(
            move || phase.get() > 1,
            || plain(10).test_id("middle").on_press(|| {}),
        ))
        .children((2..5).map(plain))
        .child(when(
            move || phase.get() > 0,
            || plain(20).test_id("last").on_press(|| {}),
        ))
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

/// For each layer of the rows in `scroll`, bottom to top: where it is, and
/// whether it is a view's.
fn row_layers(scroll: &NSView) -> Vec<(f64, bool)> {
    let container = scroll
        .subviews()
        .iter()
        .find(|v| v.class().name().to_str() == Ok("NshContainer"))
        .expect("the scroll view's container");
    let views: Vec<_> = container
        .subviews()
        .iter()
        .filter_map(|v| v.layer())
        .collect();
    let layer = container.layer().expect("the container's layer");
    // SAFETY: a getter, on the main thread.
    let layers = unsafe { layer.sublayers() };
    layers.map_or_else(Vec::new, |layers| {
        layers
            .iter()
            .filter(|l| l.frame().size.height == 20.0)
            .map(|l| (l.frame().origin.y, views.contains(&l)))
            .collect()
    })
}

/// Runs the main run loop until `done` holds, for at most 5 s.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !autoreleasepool(|_| done()) {
        assert!(Instant::now() < end, "{what}");
        autoreleasepool(|_| {
            NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
        });
    }
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    PHASE.store(0, Ordering::SeqCst);
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(760.0, 260.0), NSSize::new(360.0, 360.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe {
        window.setReleasedWhenClosed(false);
    }
    window.setTitle(&NSString::from_str("NSH scroll rows"));
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (360, 360),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    app.load(platform::App::Rust(platform::Root::of::<Rows>()));
    // In front, but neither key nor active: the user's app keeps the focus.
    window.orderFrontRegardless();
    let root = app.view();
    let seen = || find(&root, "rows").map_or_else(Vec::new, |v| row_layers(&v));
    let expect = |phase, views: &[bool]| {
        PHASE.store(phase, Ordering::SeqCst);
        let want: Vec<(f64, bool)> = views
            .iter()
            .enumerate()
            .map(|(i, view)| (20.0 * i as f64, *view))
            .collect();
        let end = Instant::now() + Duration::from_secs(5);
        until("the rows", || {
            let seen = seen();
            assert!(
                seen == want || Instant::now() < end - Duration::from_millis(500),
                "phase {phase}: {seen:?}, not {want:?}"
            );
            seen == want
        });
    };
    expect(0, &[false; 5]);
    expect(1, &[false, false, false, false, false, true]);
    expect(2, &[false, false, true, true, true, true, true]);
    println!("scroll_rows: rows below one that needs its view stay layers, in order");
    app.stop();
    window.close();
}
