//! A popover closes as its window stops being the key one: another window or
//! app came in front, by Command-Tab as by a press there.

use std::time::{Duration, Instant};

use nsh_base::popover;
use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly},
    objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSWindow, NSWindowDidResignKeyNotification,
        NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSNotificationCenter, NSPoint, NSRect, NSRunLoop, NSSize},
};

#[component]
fn Page() -> impl IntoElement {
    view().size_full().p(px(20.0)).child(
        popover()
            .default_open(true)
            .trigger(view().w(px(80.0)).h(px(24.0)))
            .child(view().w(px(80.0)).h(px(24.0)).bg(rgb(0xffffff))),
    )
}

/// Whether a panel of `window` shows its popover.
fn shown(window: &NSWindow) -> bool {
    NSApplication::sharedApplication(MainThreadMarker::from(window))
        .windows()
        .iter()
        .any(|w| w.isVisible() && w.parentWindow().as_deref() == Some(window))
}

fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "popover_key_window: {what}");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
    }
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("main thread");
    NSApplication::sharedApplication(mtm).finishLaunching();
    // SAFETY: created and retained on the main thread until closed below.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(240.0, 240.0), NSSize::new(320.0, 240.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: this scope retains the window until after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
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
    until("the popover opened", || shown(&window));

    // SAFETY: an immutable AppKit notification name and a live window.
    unsafe {
        NSNotificationCenter::defaultCenter()
            .postNotificationName_object(NSWindowDidResignKeyNotification, Some(&window));
    }
    until("the popover closed", || !shown(&window));

    app.stop();
    window.close();
    println!("popover_key_window: a popover closes as its window stops being the key one");
}
