//! A window's `capture` attribute (#7141) is its `NSWindow.sharingType`:
//! `false` is `NSWindowSharingNone`, which leaves it out of what other
//! processes read of the screen (screenshots, recordings, screen sharing);
//! `true` is the default `NSWindowSharingReadOnly`. A window opening with
//! `capture: false` is left out from its first frame, and `WindowRef.set`
//! turns it back and forth.
//!
//! With `NSH_WINDOW_CAPTURE_HOLD_MS` set, the check keeps the window on the
//! screen that long at each step and prints its window number, to look at
//! with `screencapture -l <number>` from outside.

use std::{
    sync::atomic::{AtomicU8, Ordering::SeqCst},
    time::{Duration, Instant},
};

use nsh_core::{desktop::WindowAttributes, element::desktop, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, rc::Retained},
    objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSEventMask, NSWindow, NSWindowSharingType,
        NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString},
};

const TITLE: &str = "NSH window capture";

/// Which `capture` the app sets next (0: none yet, 1: `true`, 2: `false`).
static STEP: AtomicU8 = AtomicU8::new(0);
/// The last step the app applied.
static APPLIED: AtomicU8 = AtomicU8::new(0);

#[component]
fn Content() -> impl IntoElement {
    let window = desktop::current_window();
    set_interval(Duration::from_millis(10), move || {
        let want = STEP.load(SeqCst);
        if want == APPLIED.load(SeqCst) {
            return;
        }
        let mut attrs = WindowAttributes::default();
        attrs.capture = Some(want == 1);
        window.set(attrs);
        APPLIED.store(want, SeqCst);
    });
    view()
        .flex_1()
        .bg(rgb(0xdc2626))
        .child(text("Not in captures").text_size(px(18.0)))
}

#[component]
fn CaptureApp() -> impl IntoElement {
    let mut attrs = WindowAttributes::default();
    attrs.capture = Some(false);
    desktop::window()
        .id("capture")
        .title(TITLE)
        .default_size(size(px(320.0), px(200.0)))
        .attributes(attrs)
        .content(content)
}

fn pump(ms: u64) {
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    let deadline = Instant::now() + Duration::from_millis(ms);
    // SAFETY: AppKit's immutable default run-loop mode.
    let mode = unsafe { NSDefaultRunLoopMode };
    while Instant::now() < deadline {
        if let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            NSEventMask::Any,
            Some(&NSDate::dateWithTimeIntervalSinceNow(0.005)),
            mode,
            true,
        ) {
            app.sendEvent(&event);
        }
        app.updateWindows();
    }
}

fn until<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(Instant::now() < deadline, "{what} never happened");
        pump(10);
    }
}

/// Keeps `window` on the screen to look at from outside.
fn hold(window: &NSWindow, step: &str) {
    if let Some(ms) = std::env::var("NSH_WINDOW_CAPTURE_HOLD_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        println!(
            "window_capture: {step}: window number {}, sharing type {}",
            window.windowNumber(),
            window.sharingType().0
        );
        pump(ms);
    }
}

fn apply_step(step: u8) {
    STEP.store(step, SeqCst);
    until(&format!("step {step}"), || {
        (APPLIED.load(SeqCst) == step).then_some(())
    });
    // The commit reaches AppKit on the main queue.
    pump(120);
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();

    // SAFETY: the window is created on the main thread.
    let host = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(120.0, 120.0), NSSize::new(200.0, 120.0)),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: retained until `host.close()` below.
    unsafe { host.setReleasedWhenClosed(false) };
    host.setTitle(&NSString::from_str("NSH window capture host"));
    let mut options = platform::AppOptions::default();
    options.size = (200, 120);
    let surface = platform::AppView::new(mtm, options);
    host.setContentView(Some(&surface.view()));
    surface.load(platform::App::Rust(platform::Root::of::<CaptureApp>()));

    let window: Retained<NSWindow> = until("the app's window", || {
        app.windows()
            .iter()
            .find(|w| w.title().to_string() == TITLE && w.isVisible())
    });
    pump(120);
    assert_eq!(
        window.sharingType(),
        NSWindowSharingType::None,
        "a window opening with `capture: false` is in captures"
    );
    // The host never asked: it keeps the default.
    assert_eq!(host.sharingType(), NSWindowSharingType::ReadOnly);
    hold(&window, "opened with capture: false");

    apply_step(1);
    assert_eq!(
        window.sharingType(),
        NSWindowSharingType::ReadOnly,
        "`capture: true` did not put the window back in captures"
    );
    hold(&window, "capture: true");

    apply_step(2);
    assert_eq!(
        window.sharingType(),
        NSWindowSharingType::None,
        "`capture: false` did not leave the window out of captures"
    );
    hold(&window, "capture: false");

    surface.stop();
    host.close();
    pump(50);
    println!("window_capture: ok");
}
