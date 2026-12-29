//! A popover closes as its window stops being the key one: another window or
//! app came in front, by Command-Tab as by a press there. One that stays open
//! hears once of each, also of a press that takes the keyboard.

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use nsh_base::popover;
use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, rc::Retained},
    objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSEvent, NSEventModifierFlags, NSEventType, NSWindow,
        NSWindowDidResignKeyNotification, NSWindowStyleMask,
    },
    objc2_foundation::{
        NSDate, NSNotificationCenter, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize,
    },
};

/// How often the popover that stays open heard that the user went elsewhere.
static CANCELS: AtomicUsize = AtomicUsize::new(0);

#[component]
fn Page() -> impl IntoElement {
    let popover = |closes: bool| {
        popover()
            .default_open(true)
            .close_on_press_outside(closes)
            .on_cancel(move || {
                if !closes {
                    CANCELS.fetch_add(1, Ordering::SeqCst);
                }
            })
            .trigger(view().w(px(80.0)).h(px(24.0)))
            .child(view().w(px(80.0)).h(px(24.0)).bg(rgb(0xffffff)))
    };
    view()
        .size_full()
        .p(px(20.0))
        .child(popover(true))
        .child(popover(false))
}

/// How many popovers panels of `window` show.
fn shown(window: &NSWindow) -> usize {
    NSApplication::sharedApplication(MainThreadMarker::from(window))
        .windows()
        .iter()
        .filter(|w| w.isVisible() && w.parentWindow().as_deref() == Some(window))
        .count()
}

/// Runs the main thread for `seconds`.
fn pump(seconds: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
}

fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "popover_key_window: {what}");
        pump(0.005);
    }
}

fn open_window(mtm: MainThreadMarker, style: NSWindowStyleMask) -> Retained<NSWindow> {
    // SAFETY: created on the main thread and kept until closed by `run`.
    unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(240.0, 240.0), NSSize::new(320.0, 240.0)),
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    }
}

/// `window` stops being the key one.
fn resign_key(window: &NSWindow) {
    // SAFETY: an immutable AppKit notification name and a live window.
    unsafe {
        NSNotificationCenter::defaultCenter()
            .postNotificationName_object(NSWindowDidResignKeyNotification, Some(window));
    }
}

/// A press in `window` at `time`, in seconds since the system started.
fn press(window: &NSWindow, time: f64) {
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseDown,
        NSPoint::new(10.0, 10.0),
        NSEventModifierFlags::empty(),
        time,
        window.windowNumber(),
        None,
        0,
        1,
        1.0,
    )
    .expect("a mouse event");
    NSApplication::sharedApplication(MainThreadMarker::from(window)).sendEvent(&event);
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("main thread");
    NSApplication::sharedApplication(mtm).finishLaunching();
    let window = open_window(mtm, NSWindowStyleMask::Titled);
    let app = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (320, 240),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    app.load(platform::App::Rust(platform::Root::of::<Page>()));
    crate::test_window::show_background(&window);
    let other = open_window(mtm, NSWindowStyleMask::Borderless);
    crate::test_window::show_background(&other);
    until("the popovers opened", || shown(&window) == 2);

    let cancels = || CANCELS.swap(0, Ordering::SeqCst);
    let now = || NSProcessInfo::processInfo().systemUptime();
    resign_key(&window);
    until("one popover closed", || shown(&window) == 1);
    pump(0.3);
    assert_eq!(cancels(), 1, "popover_key_window: without a press");
    press(&other, now());
    resign_key(&window);
    pump(0.3);
    assert_eq!(
        cancels(),
        1,
        "popover_key_window: a press that takes the keyboard"
    );
    // Another app's press can come after the keyboard went there. The last
    // one is over.
    pump(1.0);
    let pressed = now();
    resign_key(&window);
    pump(0.3);
    press(&other, pressed);
    pump(0.3);
    assert_eq!(cancels(), 1, "popover_key_window: a press told late");
    assert_eq!(shown(&window), 1);

    app.stop();
    other.close();
    window.close();
    println!(
        "popover_key_window: a popover closes, or hears once, as its window stops being the key one"
    );
}
