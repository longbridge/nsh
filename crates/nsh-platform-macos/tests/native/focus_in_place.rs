//! `Command::FocusInPlace` on a field leaves the scroll view around it where
//! it is, as on any other view (#9749), and `focus()` brings the field clear
//! of the viewport's edge. One line and multiline, read from a real
//! `AppView` in a window.
//!
//! `NSH_FOCUS_IN_PLACE_CHECK_ONLY=1` runs this check alone.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_base::input;
use nsh_core::{element::ScrollEvent, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly},
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSEventMask, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize},
};

const VIEWPORT: f32 = 200.0;
const FIELD: f32 = 32.0;
/// Between each field's bottom and the viewport's: less than `focus()`
/// leaves, so it scrolls a field that is wholly in view.
const GAP: f32 = 8.0;

/// What the page does next: 1 and 2 focus the line, in place and not, 3 and
/// 4 the area, 5 dismisses the keyboard and goes back to the top.
static ACTION: AtomicU8 = AtomicU8::new(0);
/// The fields' focus events and the scroll view's offsets.
static FOCUSED: Mutex<Vec<&str>> = Mutex::new(Vec::new());
static OFFSET: Mutex<f32> = Mutex::new(0.0);

#[component]
fn Page() -> impl IntoElement {
    let (page, line, area) = (element_ref(), element_ref(), element_ref());
    set_interval(Duration::from_millis(5), move || {
        match ACTION.swap(0, Ordering::SeqCst) {
            1 => line.focus_in_place(),
            2 => line.focus(),
            3 => area.focus_in_place(),
            4 => area.focus(),
            5 => {
                dismiss_keyboard();
                page.scroll_to(Point::default(), false);
            }
            _ => {}
        }
    });
    view().size_full().child(
        scroll()
            .element_ref(&page)
            .h(px(VIEWPORT))
            .on_scroll(|e: &ScrollEvent| *OFFSET.lock().unwrap() = e.offset.y.0)
            .child(view().h(px(VIEWPORT - FIELD - GAP)))
            .child(
                view()
                    .flex_row()
                    .child(
                        input()
                            .element_ref(&line)
                            .w(px(120.0))
                            .h(px(FIELD))
                            .on_focus(|| FOCUSED.lock().unwrap().push("line")),
                    )
                    .child(
                        input()
                            .multiline(true)
                            .element_ref(&area)
                            .w(px(120.0))
                            .h(px(FIELD))
                            .on_focus(|| FOCUSED.lock().unwrap().push("area")),
                    ),
            )
            .child(view().h(px(900.0))),
    )
}

/// Runs the app's events for `ms`.
fn pump(app: &NSApplication, ms: u64) {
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

/// Runs the app until `done` holds, for at most five seconds.
fn until(app: &NSApplication, what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        pump(app, 10);
    }
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(200.0, 200.0), NSSize::new(320.0, 300.0)),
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
            size: (320, 300),
            ..Default::default()
        },
    );
    window.setContentView(Some(&surface.view()));
    surface.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    app.activate();
    pump(&app, 300);

    let offset = || *OFFSET.lock().unwrap();
    for (name, in_place, focus) in [("line", 1, 2), ("area", 3, 4)] {
        for (action, scrolls) in [(in_place, false), (focus, true)] {
            FOCUSED.lock().unwrap().clear();
            ACTION.store(action, Ordering::SeqCst);
            until(&app, "the focus", || *FOCUSED.lock().unwrap() == [name]);
            if scrolls {
                until(&app, "the scroll of focus()", || offset() >= GAP - 0.5);
            } else {
                // Longer than the scroll into view takes.
                pump(&app, 600);
                assert_eq!(offset(), 0.0, "{name}: the focus in place scrolled");
            }
            ACTION.store(5, Ordering::SeqCst);
            pump(&app, 500);
            assert_eq!(offset(), 0.0, "{name}: the page did not go back");
        }
    }
    window.close();
    println!("focus in place check passed");
}
