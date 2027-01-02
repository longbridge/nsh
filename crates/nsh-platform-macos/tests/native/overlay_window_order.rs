//! An overlay opens just above its window. AppKit takes a window along when a
//! panel of it is ordered front, so a tooltip that showed as the pointer
//! rested on a window behind brought that window over the one in use, and so
//! did a hover card. Only what the user opens there comes forward with its
//! window: a right press or an assistive technology leaves the window where it
//! is, and the menu would be covered.
//!
//! An app that is not active orders no window over others, so the check says
//! that it is skipped then. Its windows are transparent.
//!
//! `NSH_OVERLAY_WINDOW_ORDER_CHECK_ONLY=1` runs it alone.

use std::{
    sync::atomic::{AtomicU8, Ordering},
    time::{Duration, Instant},
};

use nsh_core::{element::overlay, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained},
    objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent, NSEventMask,
        NSEventModifierFlags, NSEventType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{
        NSArray, NSDate, NSDefaultRunLoopMode, NSPoint, NSProcessInfo, NSRect, NSSize,
    },
};

/// What the page shows: nothing, [`TOOLTIP`] or an overlay that takes the
/// pointer.
static SHOWN: AtomicU8 = AtomicU8::new(0);
const TOOLTIP: u8 = 1;
const CARD: u8 = 2;
const MENU: u8 = 3;

#[component]
fn Page() -> impl IntoElement {
    let shown = signal(0);
    set_interval(Duration::from_millis(5), move || {
        let next = SHOWN.load(Ordering::SeqCst);
        if shown.get_untracked() != next {
            shown.set(next);
        }
    });
    let part = || {
        overlay()
            .anchor_point(|| point(px(40.0), px(40.0)))
            .child(view().w(px(80.0)).h(px(20.0)))
    };
    view()
        .size_full()
        .on_context_menu(|_: &ContextMenuEvent| SHOWN.store(MENU, Ordering::SeqCst))
        .child(when(
            move || shown.get() == TOOLTIP,
            move || part().pointer_events(PointerEvents::None),
        ))
        .child(when(move || shown.get() > TOOLTIP, part))
}

/// Runs the app until `done`, for at most five seconds.
fn until(app: &NSApplication, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    // SAFETY: AppKit's immutable default run-loop mode.
    let mode = unsafe { NSDefaultRunLoopMode };
    while !done() {
        if Instant::now() >= deadline {
            return false;
        }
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
    true
}

/// A transparent window at `x`.
fn make_window(mtm: MainThreadMarker, x: f64) -> Retained<NSWindow> {
    // SAFETY: created on the main thread and retained until it closes.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(x, 240.0), NSSize::new(300.0, 200.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: as above.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setAlphaValue(0.0);
    window.setHasShadow(false);
    window
}

/// Presses and releases a button of the mouse in `window`.
fn press(app: &NSApplication, window: &NSWindow, kinds: [NSEventType; 2]) {
    for kind in kinds {
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,
            NSPoint::new(150.0, 20.0),
            NSEventModifierFlags::empty(),
            NSProcessInfo::processInfo().systemUptime(),
            window.windowNumber(),
            None,
            0,
            1,
            1.0,
        )
        .expect("a mouse event");
        app.postEvent_atStart(&event, false);
    }
}

/// Opens the menu in `view` as an assistive technology does (`AXShowMenu`).
fn show_menu(view: &NSView) -> bool {
    // SAFETY: it takes nothing and returns a BOOL.
    let opened: bool = unsafe { msg_send![view, accessibilityPerformShowMenu] };
    opened || view.subviews().iter().any(|view| show_menu(&view))
}

pub(super) fn run() {
    SHOWN.store(0, Ordering::SeqCst);
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app.finishLaunching();
    let behind = make_window(mtm, 240.0);
    let front = make_window(mtm, 300.0);
    let options = platform::AppOptions {
        size: (300, 200),
        ..Default::default()
    };
    let surface = platform::AppView::new(mtm, options);
    behind.setContentView(Some(&surface.view()));
    surface.load(platform::App::Rust(platform::Root::of::<Page>()));
    behind.orderFront(None);
    front.makeKeyAndOrderFront(None);
    // `activate()` only asks since macOS 14: a test started from a terminal
    // would stay inactive.
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    let close = || {
        surface.stop();
        behind.close();
        front.close();
    };
    if !until(&app, || app.isActive() && front.isKeyWindow()) {
        println!(
            "overlay_window_order: skipped, the app is not active (start it from a desktop session)"
        );
        return close();
    }

    let first = || {
        // SAFETY: `orderedWindows` returns the app's windows, front to back.
        let windows: Retained<NSArray<NSWindow>> = unsafe { msg_send![&*app, orderedWindows] };
        windows.iter().find(|w| *w == behind || *w == front)
    };
    let has_panel = || {
        behind
            .childWindows()
            .is_some_and(|panels| panels.iter().any(|panel| panel.isVisible()))
    };
    let show = |what| {
        SHOWN.store(what, Ordering::SeqCst);
        assert!(until(&app, has_panel), "overlay {what} got no panel");
    };
    let hide = || {
        SHOWN.store(0, Ordering::SeqCst);
        assert!(until(&app, || !has_panel()), "the panel stayed");
    };

    for (name, what) in [("a tooltip", TOOLTIP), ("a hover card", CARD)] {
        show(what);
        assert_eq!(
            first(),
            Some(front.clone()),
            "{name} brought its window forward"
        );
        hide();
    }

    press(
        &app,
        &behind,
        [NSEventType::RightMouseDown, NSEventType::RightMouseUp],
    );
    assert!(until(&app, has_panel), "the right press opened no menu");
    assert_eq!(first(), Some(behind.clone()), "the menu is behind a window");
    hide();

    // A press opens a window over the one it is in.
    press(
        &app,
        &behind,
        [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp],
    );
    assert!(
        until(&app, || behind.isKeyWindow()),
        "the press gave no keyboard"
    );
    front.makeKeyAndOrderFront(None);
    show(CARD);
    assert_eq!(
        first(),
        Some(front.clone()),
        "a hover card brought its window over the one a press in it opened"
    );
    hide();

    assert!(show_menu(&surface.view()), "no view opens a menu");
    assert!(until(&app, has_panel), "`AXShowMenu` opened no menu");
    assert_eq!(
        first(),
        Some(behind.clone()),
        "the menu an assistive technology opened is behind a window"
    );
    close();
    println!("overlay_window_order: only a menu the user opens brings its window forward");
}
