//! `blur()` on a view that is not an input lets go of that view's own
//! keyboard focus only: a field editing elsewhere (a dialog's field that
//! took the focus as it opened) keeps editing, whether the blurred view had
//! the focus before or never had it. `dismiss_keyboard()` still ends any
//! editing. Read from a real `AppView` in a window.
//!
//! `NSH_BLUR_FOCUS_CHECK_ONLY=1` runs this check alone.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_base::input;
use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSEventMask, NSTextField, NSView,
        NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize},
};

/// What the page does next: 1 focuses the stop, 2 the field, 3 blurs the
/// stop, 4 dismisses the keyboard.
static ACTION: AtomicU8 = AtomicU8::new(0);
/// Focus and blur events, in order, as `focus field` / `blur stop`.
static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note(event: &str) {
    EVENTS.lock().unwrap().push(event.into());
}

fn events() -> Vec<String> {
    EVENTS.lock().unwrap().clone()
}

#[component]
fn Page() -> impl IntoElement {
    let (stop, field) = (element_ref(), element_ref());
    set_interval(Duration::from_millis(5), move || {
        match ACTION.swap(0, Ordering::SeqCst) {
            1 => stop.focus(),
            2 => field.focus(),
            3 => stop.blur(),
            4 => dismiss_keyboard(),
            _ => {}
        }
    });
    view()
        .size_full()
        .p(px(24.0))
        .gap(px(12.0))
        .child(
            view()
                .element_ref(&stop)
                .test_id("stop")
                .focusable(true)
                .w(px(120.0))
                .h(px(32.0))
                .on_focus(|| note("focus stop"))
                .on_blur(|| note("blur stop"))
                .child(text("Stop")),
        )
        .child(
            input()
                .element_ref(&field)
                .test_id("field")
                .w(px(240.0))
                .h(px(32.0))
                .p(px(6.0))
                .on_focus(|| note("focus field"))
                .on_blur(|| note("blur field")),
        )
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

fn text_field(view: &NSView) -> Option<Retained<NSTextField>> {
    view.subviews()
        .iter()
        .find_map(|child| match child.downcast_ref::<NSTextField>() {
            Some(field) if !field.isHiddenOrHasHiddenAncestor() => Some(field.retain()),
            _ => text_field(&child),
        })
}

fn pump(app: &NSApplication, ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    // SAFETY: AppKit's immutable default run-loop mode.
    let mode = unsafe { NSDefaultRunLoopMode };
    while Instant::now() < deadline {
        if let Some(e) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            NSEventMask::Any,
            Some(&NSDate::dateWithTimeIntervalSinceNow(0.002)),
            mode,
            true,
        ) {
            app.sendEvent(&e);
        }
        app.updateWindows();
    }
}

/// Runs the loop until `done`, failing with `what` after a few seconds.
fn until(app: &NSApplication, what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what}: {:?}", events());
        pump(app, 10);
    }
}

/// Asks the page for `action` and waits until it took it.
fn act(app: &NSApplication, action: u8) {
    ACTION.store(action, Ordering::SeqCst);
    until(app, "the page did not act", || {
        ACTION.load(Ordering::SeqCst) == 0
    });
    pump(app, 60);
}

/// Whether the first responder is `view` or inside it (a field's editor).
fn focused_in(window: &NSWindow, view: &NSView) -> bool {
    window.firstResponder().is_some_and(|r| {
        r.downcast_ref::<NSView>()
            .is_some_and(|v| v.isDescendantOf(view))
    })
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    // SAFETY: window creation and ownership on the main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(200.0, 200.0), NSSize::new(400.0, 200.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: retained here through close.
    unsafe { window.setReleasedWhenClosed(false) };
    let surface = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (400, 200),
            ..Default::default()
        },
    );
    let root = surface.view();
    window.setContentView(Some(&root));
    ACTION.store(0, Ordering::SeqCst);
    EVENTS.lock().unwrap().clear();
    surface.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    app.activate();
    until(&app, "the field did not mount", || {
        find(&root, "field").and_then(|f| text_field(&f)).is_some()
    });
    let field = find(&root, "field").unwrap();
    let stop = find(&root, "stop").unwrap();

    // The stop had the focus, the field took it: blurring the stop, which
    // no longer has it, leaves the field editing.
    act(&app, 1);
    until(&app, "the stop took no focus", || {
        focused_in(&window, &stop)
    });
    act(&app, 2);
    until(&app, "the field took no focus", || {
        focused_in(&window, &field)
    });
    act(&app, 3);
    assert!(
        focused_in(&window, &field),
        "blurring another view ended the field's editing: {:?}",
        events()
    );
    assert!(
        !events().iter().any(|e| e == "blur field"),
        "the field heard a blur: {:?}",
        events()
    );

    // The keyboard dismissed: the field lets go.
    act(&app, 4);
    until(
        &app,
        "dismissing the keyboard left the field editing",
        || !focused_in(&window, &field),
    );
    until(&app, "the field heard no blur", || {
        events().last().is_some_and(|e| e == "blur field")
    });

    // The stop focused and blurred: it lets go of its own focus.
    act(&app, 1);
    until(&app, "the stop took no focus", || {
        focused_in(&window, &stop)
    });
    act(&app, 3);
    until(&app, "blurring the stop left it focused", || {
        !focused_in(&window, &stop)
    });
    surface.stop();
    window.close();
    println!("blur_focus: a view's blur leaves another field editing; dismiss_keyboard ends it");
}
