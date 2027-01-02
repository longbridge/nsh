//! A `scroll_to` without an animation to where the fingers hold a list
//! ends their scroll: `on_scroll_end` comes after `on_scroll_drag_end`,
//! once, though the offset stays, and nothing more comes as the fingers
//! lift. At rest the same call tells of nothing. The window is ordered in
//! without activating the app, and the events go to it directly.
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_core::prelude::*;
use nsh_platform_macos as platform;
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGEvent, CGEventField, CGScrollEventUnit};
use platform::{
    objc2::{MainThreadMarker, MainThreadOnly, rc::Retained},
    objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSEvent, NSScreen, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize},
};

/// How often the test asked the app to scroll to [`AT`].
static ASKED: AtomicU32 = AtomicU32::new(0);
/// What the list told.
static HEARD: Mutex<Vec<(&str, f32)>> = Mutex::new(Vec::new());
const AT: f32 = 300.0;

#[component]
fn List() -> impl IntoElement {
    let list = element_ref();
    let done = signal(0u32);
    set_interval(Duration::from_millis(5), move || {
        let asked = ASKED.load(Ordering::SeqCst);
        if asked != done.get_untracked() {
            done.set(asked);
            list.scroll_to(Point::new(px(0.0), px(AT)), false);
        }
    });
    let hear = |what| move |at: &Point<Points>| HEARD.lock().unwrap().push((what, at.y.0));
    scroll()
        .flex_1()
        .element_ref(&list)
        .on_scroll_drag_end(hear("drag end"))
        .on_scroll_end(hear("end"))
        .child(view().h(px(4000.0)))
}

fn pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
    }
}

/// A trackpad scroll of `dy` points (content up) in gesture `phase`
/// (`CGScrollPhase`) over the middle of the window.
fn wheel(window: &NSWindow, dy: i32, phase: i64) -> Retained<NSEvent> {
    let event =
        CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, -dy, 0, 0).unwrap();
    // A window-less event's `locationInWindow` is its screen point.
    let height = NSScreen::screens(MainThreadMarker::from(window))
        .firstObject()
        .map_or(0.0, |s| s.frame().size.height);
    CGEvent::set_location(Some(&event), CGPoint::new(160.0, height - 120.0));
    CGEvent::set_integer_value_field(
        Some(&event),
        CGEventField::ScrollWheelEventScrollPhase,
        phase,
    );
    let at = NSProcessInfo::processInfo().systemUptime();
    CGEvent::set_timestamp(Some(&event), (at * 1e9) as u64);
    NSEvent::eventWithCGEvent(&event).unwrap()
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(760.0, 260.0), NSSize::new(320.0, 240.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (320, 240),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    app.load(platform::App::Rust(platform::Root::of::<List>()));
    crate::test_window::show_invisible(&window);
    pump(800);

    let send = |dy, phase| {
        window.sendEvent(&wheel(&window, dy, phase));
        pump(10);
    };
    send(0, 1);
    for _ in 0..15 {
        send(20, 2);
    }
    ASKED.fetch_add(1, Ordering::SeqCst);
    pump(200);
    let held = HEARD.lock().unwrap().clone();
    send(0, 4);
    pump(400);
    ASKED.fetch_add(1, Ordering::SeqCst);
    pump(200);
    let after = std::mem::take(&mut *HEARD.lock().unwrap());
    window.close();
    assert_eq!(held, [("drag end", AT), ("end", AT)]);
    assert_eq!(after, held, "nothing as the fingers lift, or at rest");
}
