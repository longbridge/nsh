//! A secondary press on a text field, whose own menu tracks the mouse and
//! keeps the release: a view around the field that listens to `onMouseDown`
//! hears the press, and the release once, as the menu opens. Read from a
//! real `AppView` in a window.
//!
//! `NSH_MOUSE_DOWN_CHECK_ONLY=1` runs this check alone.

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use nsh_base::input;
use nsh_core::{MouseEvent, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSEvent, NSEventMask,
        NSEventModifierFlags, NSEventType, NSMenu, NSMenuDidBeginTrackingNotification, NSView,
        NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{
        NSDate, NSDefaultRunLoopMode, NSNotification, NSNotificationCenter, NSPoint, NSProcessInfo,
        NSRect, NSSize,
    },
};

/// What the views heard and the menus that opened, in order.
static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note(event: String) {
    EVENTS.lock().unwrap().push(event);
}

fn events() -> Vec<String> {
    EVENTS.lock().unwrap().clone()
}

#[component]
fn Page() -> impl IntoElement {
    view().size_full().p(px(16.0)).child(
        view()
            .on_mouse_down(|e: &MouseEvent| note(format!("down {:?}", e.button.unwrap())))
            .on_mouse_up(|e: &MouseEvent| note(format!("up {:?}", e.button.unwrap())))
            .child(
                input()
                    .test_id("area")
                    .multiline(true)
                    .default_value("Line 1")
                    .w(px(240.0))
                    .h(px(56.0)),
            ),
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

fn mouse_event(
    kind: NSEventType,
    point: NSPoint,
    window: isize,
    flags: NSEventModifierFlags,
) -> Retained<NSEvent> {
    NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind,
        point,
        flags,
        NSProcessInfo::processInfo().systemUptime(),
        window,
        None,
        0,
        1,
        1.0,
    )
    .unwrap()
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
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what}: {:?}", events());
        pump(app, 10);
    }
}

/// Closes the open `menu` once a view heard a release, after `tries` looks
/// 20 ms apart at the latest.
fn close_heard(menu: dispatch2::MainThreadBound<Retained<NSMenu>>, tries: u32) {
    dispatch2::DispatchQueue::main()
        .after(Duration::from_millis(20).try_into().unwrap(), move || {
            if tries > 0 && !events().iter().any(|e| e.starts_with("up")) {
                return close_heard(menu, tries - 1);
            }
            note("menu".into());
            menu.get(MainThreadMarker::new().unwrap()).cancelTracking();
        })
        .unwrap();
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    // SAFETY: window creation and ownership on the main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(240.0, 220.0), NSSize::new(400.0, 260.0)),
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
            size: (400, 260),
            ..Default::default()
        },
    );
    let root = surface.view();
    window.setContentView(Some(&root));
    EVENTS.lock().unwrap().clear();
    surface.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    app.activate();
    until(&app, "the input did not mount", || {
        find(&root, "area").is_some_and(|v| v.frame().size.width > 0.0)
    });
    let area = find(&root, "area").unwrap();
    let at = area.convertPoint_toView(NSPoint::new(16.0, 16.0), None);

    // Each menu closes once the views heard the release.
    let block = block2::RcBlock::new(|opened: std::ptr::NonNull<NSNotification>| {
        // SAFETY: the center passes a valid notification, whose object is
        // the menu.
        let menu = unsafe { opened.as_ref() }
            .object()
            .and_then(|menu| menu.downcast::<NSMenu>().ok());
        let Some(menu) = menu else { return };
        let menu = dispatch2::MainThreadBound::new(menu, MainThreadMarker::new().unwrap());
        close_heard(menu, 250);
    });
    // SAFETY: posted and run on the main thread; removed below.
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSMenuDidBeginTrackingNotification),
            None,
            None,
            &block,
        )
    };
    let number = window.windowNumber();
    for (what, down, up, flags) in [
        (
            "a secondary click",
            NSEventType::RightMouseDown,
            NSEventType::RightMouseUp,
            NSEventModifierFlags::empty(),
        ),
        (
            "a Control-click",
            NSEventType::LeftMouseDown,
            NSEventType::LeftMouseUp,
            NSEventModifierFlags::Control,
        ),
    ] {
        EVENTS.lock().unwrap().clear();
        app.postEvent_atStart(&mouse_event(down, at, number, flags), false);
        app.postEvent_atStart(&mouse_event(up, at, number, flags), false);
        until(&app, what, || events().iter().any(|e| e == "menu"));
        pump(&app, 200);
        assert_eq!(events(), ["down Right", "up Right", "menu"], "{what}");
    }
    // SAFETY: an observer token of the default center.
    unsafe { NSNotificationCenter::defaultCenter().removeObserver(observer.as_ref()) };
    window.close();
}
