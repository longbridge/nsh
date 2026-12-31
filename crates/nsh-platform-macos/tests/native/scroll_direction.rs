//! A trackpad scroll over a row that swipes (a horizontal scroll view that
//! snaps), in a list, goes to one of the two by the direction of its first
//! points, not of its first event: that of a vertical scroll may be a point
//! sideways, and the row then took the whole of it, moved by what was meant
//! for the list. The window is ordered in without activating the app, and
//! the events go to the window directly, so the check takes the focus from
//! no one.

use std::time::{Duration, Instant};

use nsh_core::prelude::*;
use nsh_platform_macos as platform;
use objc2_core_graphics::{CGEvent, CGEventField, CGScrollEventUnit};
use platform::{
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent,
        NSScreen, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize},
};

/// The window's content size.
const SIZE: (f64, f64) = (360.0, 300.0);
/// Where the gestures land, in the window's content (from its top left):
/// over the second row.
const AT: (f64, f64) = (180.0, 90.0);

#[component]
fn Rows() -> impl IntoElement {
    scroll()
        .test_id("list")
        .flex_1()
        .child(view().children((0..40).map(|i| {
            scroll()
                .test_id(&format!("row {i}"))
                .horizontal()
                .snap_offsets(vec![px(0.0)])
                .h(px(60.0))
                .child(text(format!("Row {i}")).w(px(900.0)))
                .into_element()
        })))
}

fn pump(ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
    }
}

/// A trackpad scroll moving the content by `(dx, dy)` points (positive:
/// left / up) in gesture `phase` (`CGScrollPhase`), stamped `at` seconds.
fn wheel(window: &NSWindow, dx: i32, dy: i32, phase: i64, at: f64) -> Retained<NSEvent> {
    let event =
        CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, -dy, -dx, 0).unwrap();
    // A window-less event's `locationInWindow` is its screen point (y up
    // from the primary display's bottom): place it at the window point.
    let main_height = NSScreen::screens(MainThreadMarker::from(window))
        .firstObject()
        .map_or(0.0, |s| s.frame().size.height);
    let content_height = window.contentView().unwrap().frame().size.height;
    CGEvent::set_location(
        Some(&event),
        objc2_core_foundation::CGPoint::new(AT.0, main_height - (content_height - AT.1)),
    );
    CGEvent::set_integer_value_field(
        Some(&event),
        CGEventField::ScrollWheelEventScrollPhase,
        phase,
    );
    CGEvent::set_timestamp(Some(&event), (at * 1e9) as u64);
    NSEvent::eventWithCGEvent(&event).unwrap()
}

/// The view under `view` whose accessibility identifier is `id`.
fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|s| s.to_string() == id)
    {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|child| find(&child, id))
}

/// How far the scroll view `id` shows its content off its start: the
/// translation of its (or its container's) layer's `sublayerTransform`, or
/// its bounds origin once committed.
fn offset(root: &NSView, id: &str) -> f64 {
    let view = find(root, id).unwrap_or_else(|| panic!("no view `{id}`"));
    let own = |v: &NSView| {
        let b = v.bounds().origin;
        let t = v
            .layer()
            .map(|l| l.sublayerTransform())
            .map_or((0.0, 0.0), |t| (t.m41, t.m42));
        b.x.abs().max(b.y.abs()).max(t.0.abs()).max(t.1.abs())
    };
    view.subviews()
        .iter()
        .map(|c| own(&c))
        .fold(own(&view), f64::max)
}

/// Scrolls by `moves` over the second row, and returns how far that moved
/// the list and the row, the fingers still down.
fn scrolled(moves: &[(i32, i32)]) -> (f64, f64) {
    let mtm = MainThreadMarker::new().unwrap();
    let frame = NSRect::new(NSPoint::new(700.0, 300.0), NSSize::new(SIZE.0, SIZE.1));
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    let surface = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (SIZE.0 as i32, SIZE.1 as i32),
            ..Default::default()
        },
    );
    window.setContentView(Some(&surface.view()));
    surface.load(platform::App::Rust(platform::Root::of::<Rows>()));
    window.orderFrontRegardless();
    pump(1200);

    // Stamped as the system stamps events: seconds since it started.
    let mut t = NSProcessInfo::processInfo().systemUptime();
    let mut send = |dx: i32, dy: i32, phase: i64| {
        window.sendEvent(&wheel(&window, dx, dy, phase, t));
        t += 0.016;
        pump(16);
    };
    send(0, 0, 1);
    for &(dx, dy) in moves {
        send(dx, dy, 2);
    }
    pump(50);
    let root = surface.view();
    let moved = (offset(&root, "list"), offset(&root, "row 1"));
    send(0, 0, 4);
    pump(100);
    surface.stop();
    window.close();
    moved
}

pub(super) fn run() {
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();

    let down = scrolled(&[&[(1, 0), (0, 2)][..], &[(0, 12); 8]].concat());
    let aside = scrolled(&[&[(0, 1), (2, 0)][..], &[(12, 0); 8]].concat());
    println!("scroll direction: down {down:?}, aside {aside:?} (list, row)");
    assert!(
        (down.0 - 98.0).abs() < 1.0 && down.1 < 0.5,
        "a vertical scroll that began a point sideways is the list's: {down:?}"
    );
    assert!(
        aside.0 < 1.5 && (aside.1 - 98.0).abs() < 1.0,
        "a swipe that began a point down is the row's: {aside:?}"
    );
    println!("scroll direction: ok");
}
