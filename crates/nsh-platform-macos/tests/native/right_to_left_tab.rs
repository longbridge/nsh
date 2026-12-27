//! Tab goes through a row that scrolls sideways from its first item to its
//! last whichever way it is laid out: a scroll view laid out left to right,
//! one laid out right to left and a list laid out right to left, whose first
//! items are furthest right. A row that turns around as it shows goes the
//! other way from then on. The order is AppKit's, read from the window's
//! first responder in a real `AppView`, Tab sent as AppKit sends the key.
//!
//! `NSH_RIGHT_TO_LEFT_TAB_CHECK_ONLY=1` runs this check alone; with
//! `-AppleTextDirection YES -NSForceRightToLeftWritingDirection YES` after
//! `--ignored` it runs as on a Mac in a right-to-left language.
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSEvent, NSEventModifierFlags,
        NSEventType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize, NSString},
};

/// Whether the third row is laid out right to left.
static TURNED: AtomicBool = AtomicBool::new(false);

fn stop(id: String) -> impl IntoElement {
    view().test_id(&id).w(px(60.0)).h(px(28.0)).on_press(|| {})
}

#[component]
fn Page() -> impl IntoElement {
    let turned = signal(false);
    set_interval(Duration::from_millis(5), move || {
        let now = TURNED.load(Ordering::SeqCst);
        if turned.get_untracked() != now {
            turned.set(now);
        }
    });
    let row = |name: &'static str| {
        (1..=3).fold(
            scroll().horizontal().w(px(300.0)).h(px(28.0)),
            move |row, at| row.child(stop(format!("{name}{at}"))),
        )
    };
    view()
        .size_full()
        .p(px(12.0))
        .gap(px(6.0))
        .child(row("L").direction(LayoutDirection::Ltr))
        .child(row("R").direction(LayoutDirection::Rtl))
        .child(row("T").direction(move || {
            if turned.get() {
                LayoutDirection::Rtl
            } else {
                LayoutDirection::Ltr
            }
        }))
        .child(
            list(3, |at| stop(format!("M{}", at.index() + 1)))
                .horizontal()
                .estimated_item_size(px(60.0))
                .direction(LayoutDirection::Rtl)
                .w(px(300.0))
                .h(px(28.0)),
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

/// The test id of the stop that has the focus.
fn focused(window: &NSWindow) -> Option<String> {
    let view = window.firstResponder()?.downcast::<NSView>().ok()?;
    view.accessibilityIdentifier()
        .map(|id| id.to_string())
        .filter(|id| !id.is_empty())
}

/// Tab (or Shift+Tab), sent to the window as AppKit sends the key.
fn tab(window: &NSWindow, backward: bool) {
    let (flags, chars) = if backward {
        (NSEventModifierFlags::Shift, "\u{19}")
    } else {
        (NSEventModifierFlags::empty(), "\t")
    };
    let chars = NSString::from_str(chars);
    for kind in [NSEventType::KeyDown, NSEventType::KeyUp] {
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            kind,
            NSPoint::new(0.0, 0.0),
            flags,
            NSProcessInfo::processInfo().systemUptime(),
            window.windowNumber(),
            None,
            &chars,
            &chars,
            false,
            48,
        )
        .expect("a key event");
        window.sendEvent(&event);
    }
}

fn pump(ms: u64) {
    NSRunLoop::currentRunLoop()
        .runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(ms as f64 / 1000.0));
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        pump(5);
    }
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    // SAFETY: a plain titled window, released by its owner.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(360.0, 240.0)),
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
            size: (360, 240),
            ..Default::default()
        },
    );
    let root = view.view();
    window.setContentView(Some(&root));
    TURNED.store(false, Ordering::SeqCst);
    view.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    until("the page mounts", || find(&root, "M3").is_some());
    pump(100);

    // From the first stop through the other eleven and around to it.
    let walk = |backward: bool| -> String {
        let first = find(&root, "L1").unwrap();
        assert!(window.makeFirstResponder(Some(&first)));
        let ids: Vec<_> = (0..12)
            .map(|_| {
                tab(&window, backward);
                focused(&window).unwrap_or_else(|| "none".into())
            })
            .collect();
        ids.join(" ")
    };
    let orders = || [walk(false), walk(true)];
    let open = orders();
    TURNED.store(true, Ordering::SeqCst);
    let x = |id| {
        let view = find(&root, id).unwrap();
        view.convertRect_toView(view.bounds(), None).origin.x
    };
    until("the row turns around", || x("T1") > x("T3"));
    let turned = orders();
    window.close();

    // The same both times: the first item comes first either way.
    let expected = [
        "L2 L3 R1 R2 R3 T1 T2 T3 M1 M2 M3 L1",
        "M3 M2 M1 T3 T2 T1 R3 R2 R1 L3 L2 L1",
    ];
    assert_eq!(open, expected, "Tab and Shift+Tab");
    assert_eq!(turned, expected, "Tab and Shift+Tab, the row turned around");
    println!("right to left tab: ok");
}
