//! AppKit checks the spelling a moment after a key and offers a correction
//! ("three" becomes "Three" at the start of a sentence) in a bubble, which
//! takes the next arrow key. An input deleted in between must not get one:
//! nobody sees it, and the arrow key is lost to whatever is typed in next.
//!
//! `NSH_DELETED_CORRECTION_CHECK_ONLY=1` runs this check alone.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use nsh_base::input;
use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSEvent, NSEventModifierFlags, NSEventType, NSTextView,
        NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{
        NSDate, NSPoint, NSProcessInfo, NSRange, NSRect, NSRunLoop, NSSize, NSString,
    },
};

/// The test clears it for the app to unmount the first input.
static SHOW: AtomicBool = AtomicBool::new(true);

/// The test clears it for the second input to become a single line, which
/// takes another native view.
static MULTILINE: AtomicBool = AtomicBool::new(true);

/// The text the other input holds from the start.
const OTHER: &str = "abcdef";

#[component]
fn Page() -> impl IntoElement {
    let show = signal(true);
    let multiline = signal(true);
    set_interval(Duration::from_millis(5), move || {
        show.set(SHOW.load(Ordering::SeqCst));
        multiline.set(MULTILINE.load(Ordering::SeqCst));
    });
    let field = || input().w(px(200.0)).h(px(60.0));
    let area = move || field().multiline(true);
    view()
        .p(px(12.0))
        .gap(px(8.0))
        .child(when(move || show.get(), area))
        .child(field().multiline(move || multiline.get()))
        .child(area().default_value(OTHER))
}

/// The text view holding `text`.
fn editor(view: &NSView, text: &str) -> Option<Retained<NSTextView>> {
    if let Some(editor) = view.downcast_ref::<NSTextView>()
        && editor.string().to_string() == text
    {
        return Some(editor.retain());
    }
    view.subviews().iter().find_map(|v| editor(&v, text))
}

fn run_for(time: Duration) {
    let end = Instant::now() + time;
    while Instant::now() < end {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < end, "{what} never happened");
        run_for(Duration::from_millis(5));
    }
}

/// Presses a key as the keyboard does, through the application: AppKit only
/// offers a correction for what was typed, and the bubble looks for its key
/// there.
fn press(
    app: &NSApplication,
    window: &NSWindow,
    key: &str,
    code: u16,
    flags: NSEventModifierFlags,
) {
    let key = NSString::from_str(key);
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            kind,
            NSPoint::ZERO,
            flags,
            NSProcessInfo::processInfo().systemUptime(),
            window.windowNumber(),
            None,
            &key,
            &key,
            false,
            code,
        )
        .expect("a key event");
        app.sendEvent(&event);
    }
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    SHOW.store(true, Ordering::SeqCst);
    MULTILINE.store(true, Ordering::SeqCst);
    // SAFETY: a plain titled window, released by its owner.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(320.0, 200.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the retained window owns its lifetime after close.
    unsafe { window.setReleasedWhenClosed(false) };
    let view = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (320, 200),
            ..Default::default()
        },
    );
    let root = view.view();
    window.setContentView(Some(&root));
    view.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    app.activate();
    until("the inputs' mount", || {
        editor(&root, "").is_some() && editor(&root, OTHER).is_some()
    });
    let other = editor(&root, OTHER).unwrap();

    for (what, stays) in [
        ("a deleted input", &SHOW),
        ("a replaced editor", &MULTILINE),
    ] {
        let typed = editor(&root, "").unwrap();
        assert!(
            typed.isAutomaticSpellingCorrectionEnabled(),
            "{what} offers no corrections to begin with"
        );
        assert!(window.makeFirstResponder(Some(&typed)));
        if let Some(context) = typed.inputContext() {
            context.activate();
        }
        let none = NSEventModifierFlags::empty();
        for (letter, code) in [("t", 17), ("h", 4), ("r", 15), ("e", 14), ("e", 14)] {
            press(&app, &window, letter, code, none);
            run_for(Duration::from_millis(20));
        }
        assert_eq!(typed.string().to_string(), "three");
        // Gone right after the last letter, before the check's answer.
        // `typed` holds the view, as AppKit does in some launches.
        stays.store(false, Ordering::SeqCst);
        until("the view's removal", || typed.window().is_none());
        assert!(window.makeFirstResponder(Some(&other)));
        other.setSelectedRange(NSRange::new(OTHER.len(), 0));
        run_for(Duration::from_secs(1));
        let arrow = NSEventModifierFlags::Function | NSEventModifierFlags::NumericPad;
        press(&app, &window, "\u{f702}", 123, arrow);
        assert_eq!(
            other.selectedRange(),
            NSRange::new(OTHER.len() - 1, 0),
            "the correction of {what} took the arrow key"
        );
    }
    println!("deleted_correction: ok");
    window.close();
}
