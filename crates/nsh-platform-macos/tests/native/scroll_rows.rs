//! Plain rows of a scroll view stay layers when rows that need their views
//! come in among them, and all are drawn and pressed in the order of the
//! rows: AppKit puts the layers of child views above the others, whose
//! `zPosition` makes up for it. The window is ordered in without activating
//! the app.
use std::{
    sync::atomic::{AtomicU32, AtomicUsize, Ordering},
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
        NSAccessibility, NSApplication, NSBackingStoreType, NSEvent, NSEventModifierFlags,
        NSEventType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize, NSString},
};

/// 1 adds a row at the end, 2 one after the second row too, 3 takes the last
/// one out, 4 puts a plain one before the one in the middle.
static PHASE: AtomicU32 = AtomicU32::new(0);
/// Presses of the row after the second one.
static PRESSES: AtomicUsize = AtomicUsize::new(0);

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
        .child(when(move || phase.get() > 3, || plain(30)))
        .child(when(
            move || phase.get() > 1,
            || {
                plain(10).test_id("middle").on_press(|| {
                    PRESSES.fetch_add(1, Ordering::SeqCst);
                })
            },
        ))
        // Over the lower part of the row before it.
        .child(plain(2).mt(px(-8.0)))
        .children((3..5).map(plain))
        .child(when(
            move || matches!(phase.get(), 1 | 2),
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
    let mut rows: Vec<_> = layers
        .iter()
        .flat_map(|layers| layers.iter())
        .filter(|l| l.frame().size.height == 20.0)
        .collect();
    // As Core Animation draws them.
    rows.sort_by(|a, b| a.zPosition().total_cmp(&b.zPosition()));
    rows.iter()
        .map(|l| (l.frame().origin.y, views.contains(l)))
        .collect()
}

/// A left click at `(x, y)` of the window's content, from its top left.
fn click(window: &NSWindow, x: f64, y: f64) {
    let height = window.contentView().unwrap().frame().size.height;
    for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
        let e = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,
            NSPoint::new(x, height - y),
            NSEventModifierFlags::empty(),
            NSProcessInfo::processInfo().systemUptime(),
            window.windowNumber(),
            None,
            0,
            1,
            1.0,
        )
        .unwrap();
        window.sendEvent(&e);
    }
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
    let expect = |phase, want: &[(f64, bool)]| {
        PHASE.store(phase, Ordering::SeqCst);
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
    let (layer, view) = (false, true);
    let plain = [
        (0.0, layer),
        (20.0, layer),
        (32.0, layer),
        (52.0, layer),
        (72.0, layer),
    ];
    let with_middle = [
        (0.0, layer),
        (20.0, layer),
        (40.0, view),
        (52.0, layer),
        (72.0, layer),
        (92.0, layer),
    ];
    let and = |rows: &[(f64, bool)], last| [rows, &[last]].concat();
    expect(0, &plain);
    expect(1, &and(&plain, (92.0, view)));
    expect(2, &and(&with_middle, (112.0, view)));
    // The plain row over its lower part is pressed there, not it.
    let presses = || PRESSES.load(Ordering::SeqCst);
    click(&window, 30.0, 56.0);
    click(&window, 30.0, 46.0);
    until("a press", || presses() > 0);
    click(&window, 30.0, 46.0);
    until("a second press", || presses() > 1);
    assert_eq!(presses(), 2, "the press on the row over it");
    expect(3, &with_middle);
    expect(
        4,
        &[
            (0.0, layer),
            (20.0, layer),
            (40.0, layer),
            (60.0, view),
            (72.0, layer),
            (92.0, layer),
            (112.0, layer),
        ],
    );
    println!("scroll_rows: plain rows stay layers among views, in the order of the rows");
    app.stop();
    window.close();
}
