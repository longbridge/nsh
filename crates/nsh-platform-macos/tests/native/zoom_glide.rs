//! A zoomable scroll view whose content fits across stays still that way
//! under a trackpad, as a view that scrolls one way does: fingers rarely
//! move straight, and content stretched across by them would both sway and,
//! past its edge as they lift, take no glide. Zoomed in past the viewport
//! it moves both ways, and one way past an edge does not keep the other
//! from gliding on. The window is ordered in without activating the app.
use std::time::{Duration, Instant};

use nsh_core::prelude::*;
use nsh_platform_macos as platform;
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGEvent, CGEventField, CGScrollEventUnit};
use platform::{
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent,
        NSScreen, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize, NSString},
};

/// How far down the fingers take the content, in all their events (points).
const DRAGGED: f64 = 240.0;
/// Where the events land, in the window's content (AppKit's, y up).
const AT: (f64, f64) = (200.0, 120.0);

/// Pages 300 points wide in a viewport of 420, shown at `zoom`.
fn pages(zoom: f32) -> impl IntoElement {
    scroll()
        .test_id("pages")
        .flex_1()
        .zoom_range(0.5, 4.0)
        .zoom(zoom)
        .center_content(true)
        .child(view().test_id("content").w(px(300.0)).h(px(8000.0)))
}

#[component]
fn Fitting() -> impl IntoElement {
    pages(1.0)
}

#[component]
fn Wider() -> impl IntoElement {
    pages(2.0)
}

fn pump(ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.002));
    }
}

/// A trackpad scroll by `(dx, dy)` points in gesture `phase` and momentum
/// `momentum` (`CGScrollPhase` / `CGMomentumScrollPhase`; 0: none).
fn wheel(window: &NSWindow, (dx, dy): (i32, i32), phase: i64, momentum: i64) -> Retained<NSEvent> {
    let event =
        CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, -dy, -dx, 0).unwrap();
    // A window-less event's `locationInWindow` is its screen point (y up
    // from the primary display's bottom): place it at the window point.
    let main_height = NSScreen::screens(MainThreadMarker::from(window))
        .firstObject()
        .map_or(0.0, |s| s.frame().size.height);
    CGEvent::set_location(Some(&event), CGPoint::new(AT.0, main_height - AT.1));
    if phase != 0 {
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::ScrollWheelEventScrollPhase,
            phase,
        );
    }
    if momentum != 0 {
        CGEvent::set_integer_value_field(
            Some(&event),
            CGEventField::ScrollWheelEventMomentumPhase,
            momentum,
        );
    }
    let at = NSProcessInfo::processInfo().systemUptime();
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

/// Where `content` shows in `pages` (points), through the layers: what the
/// frames show.
fn shown(pages: &NSView, content: &NSView) -> CGPoint {
    let (pages, content) = (pages.layer().unwrap(), content.layer().unwrap());
    content.convertPoint_toLayer(CGPoint::new(0.0, 0.0), Some(&pages))
}

/// What a flick down with fingers that drift across did, in points.
#[derive(Debug)]
struct Flick {
    /// How far the content was across at the most, from where it was.
    sway: f64,
    /// How far down it went after the fingers lifted.
    glided: f64,
}

/// Flicks down by 20 points an event, `across` in each, from the left edge.
fn check(app: fn() -> platform::Root, across: i32) -> Flick {
    let mtm = MainThreadMarker::new().unwrap();
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(800.0, 300.0), NSSize::new(420.0, 240.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str("NSH zoom glide"));
    let options = platform::AppOptions {
        size: (420, 240),
        ..Default::default()
    };
    let surface = platform::AppView::new(mtm, options);
    window.setContentView(Some(&surface.view()));
    surface.load(platform::App::Rust(app()));
    // In front, but neither key nor active: the user's app keeps the focus.
    crate::test_window::show_invisible(&window);
    pump(1500);
    // The view AppKit hands the pointer's events to there: NSH's root,
    // whose `hitTest:` takes every mouse event inside it.
    let root: Retained<NSView> = {
        let content = window.contentView().unwrap();
        let p = NSPoint::new(AT.0, AT.1);
        // SAFETY: a superview's point, as hitTest: takes.
        let outer = unsafe { content.superview() };
        let p = outer.map_or(p, |o| o.convertPoint_fromView(p, None));
        content.hitTest(p).unwrap()
    };
    let pages = find(&surface.view(), "pages").expect("the pages");
    let content = find(&surface.view(), "content").expect("their content");
    // The fingers' events go through the window, as AppKit sends them;
    // the momentum's to the view (AppKit drops synthesized momentum events
    // at the window and hands the system's to the view the gesture took).
    let send = |e: Retained<NSEvent>| {
        if e.momentumPhase().is_empty() {
            window.sendEvent(&e);
        } else {
            root.scrollWheel(&e);
        }
        pump(8);
    };

    // To the left edge, where wider content does not start.
    send(wheel(&window, (0, 0), 1, 0));
    for _ in 0..10 {
        send(wheel(&window, (-60, 0), 2, 0));
    }
    send(wheel(&window, (0, 0), 4, 0));
    pump(700);
    let start = shown(&pages, &content);
    let mut sway = 0f64;
    let mut look = || {
        let at = shown(&pages, &content);
        sway = sway.max((at.x - start.x).abs());
        (at.y - start.y).abs()
    };
    send(wheel(&window, (0, 0), 1, 0));
    for _ in 0..12 {
        send(wheel(&window, (across, 20), 2, 0));
        look();
    }
    send(wheel(&window, (0, 0), 4, 0));
    send(wheel(&window, (0, 20), 0, 1));
    let mut end = 0.0;
    for _ in 0..150 {
        send(wheel(&window, (0, 20), 0, 2));
        end = look();
    }
    send(wheel(&window, (0, 0), 0, 3));
    let flick = Flick {
        sway,
        glided: end - DRAGGED,
    };
    println!("zoom glide, {across} across: {flick:?}");
    surface.stop();
    window.close();
    flick
}

pub(super) fn run() {
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();

    let straight = check(platform::Root::of::<Fitting>, 0);
    assert!(straight.glided > 200.0, "a flick glides ({straight:?})");
    // 48 points across in all, which a rubber band would show as 2.4.
    for across in [4, -4] {
        let drifting = check(platform::Root::of::<Fitting>, across);
        assert!(
            drifting.sway < 0.1,
            "content that fits across stays still that way ({drifting:?})"
        );
        assert!(
            drifting.glided > 200.0,
            "fingers that drift across flick as far ({drifting:?})"
        );
    }
    // Wider than the viewport and at its left edge, it stretches past that.
    let edge = check(platform::Root::of::<Wider>, -4);
    assert!(
        (1.0..5.0).contains(&edge.sway) && edge.glided > 200.0,
        "past an edge across, content still glides on down ({edge:?})"
    );
}
