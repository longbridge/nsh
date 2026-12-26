//! Events targeting a `PopupPanel` that closed while the event was in flight
//! (or targeting an unrelated `NSWindow`) must never fall back to converting
//! the foreign window's local `locationInWindow` directly against the root
//! view, which mapped small `(x, y)` coordinates onto the bottom-left of the
//! main window.
//!
//! ```sh
//! NSH_CLOSED_POPUP_COORDS_CHECK_ONLY=1 cargo test -p nsh-platform-macos --test native -- --ignored
//! ```

use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use nsh_base::popover;
use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent,
        NSEventMask, NSEventModifierFlags, NSEventType, NSTrackingAreaOptions, NSView, NSWindow,
        NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize},
};

const SIZE: (f64, f64) = (600.0, 500.0);
static POPOVER_OPEN: AtomicBool = AtomicBool::new(false);
static BOTTOM_LEFT_PRESSES: AtomicUsize = AtomicUsize::new(0);

#[component]
fn Scene() -> impl IntoElement {
    let open = signal(false);
    set_interval(Duration::from_millis(5), move || {
        open.set(POPOVER_OPEN.load(Ordering::SeqCst));
    });
    view()
        .size_full()
        .relative()
        .child(
            view()
                .test_id("bottom-left")
                .absolute()
                .left(px(0.0))
                .bottom(px(0.0))
                .w(px(160.0))
                .h(px(48.0))
                .on_press(|| {
                    BOTTOM_LEFT_PRESSES.fetch_add(1, Ordering::SeqCst);
                })
                .child(text("Archived")),
        )
        .child(
            view()
                .absolute()
                .left(px(420.0))
                .top(px(40.0))
                .child(
                    popover()
                        .open(move || Some(open.get()))
                        .placement(Placement::Bottom)
                        .trigger(
                            view()
                                .test_id("popover-trigger")
                                .w(px(120.0))
                                .h(px(32.0))
                                .child(text("Trigger")),
                        )
                        .child(
                            view()
                                .p(px(8.0))
                                .w(px(120.0))
                                .h(px(64.0))
                                .bg(rgb(0xffffff))
                                .child(text("Popup body")),
                        ),
                ),
        )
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

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !done() {
        assert!(Instant::now() < deadline, "closed_popup_coords: {what}");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
    }
}

fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|ident| ident.to_string() == id)
    {
        return Some(Retained::from(view));
    }
    view.subviews().iter().find_map(|child| find(&child, id))
}

fn tracking_root(target: &NSView) -> Retained<NSView> {
    let mut view: Retained<NSView> = Retained::from(target);
    loop {
        if view.trackingAreas().iter().any(|area| {
            area.options()
                .contains(NSTrackingAreaOptions::ActiveAlways | NSTrackingAreaOptions::MouseMoved)
        }) {
            return view;
        }
        // SAFETY: mounted view's superview is alive on the main thread.
        view = unsafe { view.superview() }.expect("root view with tracking area");
    }
}

fn child_panels(owner: &NSWindow) -> Vec<Retained<NSWindow>> {
    let mtm = MainThreadMarker::from(owner);
    NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
        .filter(|w| w.isVisible() && w.parentWindow().as_deref() == Some(owner))
        .collect()
}

fn left_event(window: &NSWindow, kind: NSEventType, at: NSPoint) -> Retained<NSEvent> {
    NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind,
        at,
        NSEventModifierFlags::empty(),
        NSProcessInfo::processInfo().systemUptime(),
        window.windowNumber(),
        None,
        0,
        1,
        if kind == NSEventType::LeftMouseDown { 1.0 } else { 0.0 },
    )
    .expect("synthetic left mouse event")
}

pub(super) fn run() {
    POPOVER_OPEN.store(false, Ordering::SeqCst);
    BOTTOM_LEFT_PRESSES.store(0, Ordering::SeqCst);

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();

    // SAFETY: created and retained on the main thread until closed below.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(160.0, 200.0), NSSize::new(SIZE.0, SIZE.1)),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: retained window lives until closed below.
    unsafe { window.setReleasedWhenClosed(false) };

    let app_view = platform::AppView::new(
        mtm,
        platform::AppOptions {
            size: (SIZE.0 as i32, SIZE.1 as i32),
            ..Default::default()
        },
    );
    let container = app_view.view();
    window.setContentView(Some(&container));
    app_view.load(platform::App::Rust(platform::Root::of::<Scene>()));
    window.orderFront(None);

    until("bottom-left mounted", || {
        find(&container, "bottom-left").is_some()
    });
    let bottom_left = find(&container, "bottom-left").expect("bottom-left");
    let root = tracking_root(&bottom_left);

    // 1. Open popover near top-right, capture its PopupPanel, then close it so
    //    it is no longer in `popup::OPEN`.
    POPOVER_OPEN.store(true, Ordering::SeqCst);
    until("popover panel opened", || !child_panels(&window).is_empty());
    let panel = child_panels(&window)
        .into_iter()
        .next()
        .expect("popover panel");
    let host = panel.contentView().expect("popup host");

    POPOVER_OPEN.store(false, Ordering::SeqCst);
    until("popover panel closed", || child_panels(&window).is_empty());

    // Deliver a click targeted at the closed panel at `(20, 20)` in panel-local
    // coordinates. Previously `popup::event_point` returned `None` and
    // `dispatch_event` fell back to converting `(20, 20)` against `root`'s own
    // window, which landed at `(20, 480)` right on top of `bottom-left`.
    let panel_down = left_event(&panel, NSEventType::LeftMouseDown, NSPoint::new(20.0, 20.0));
    let panel_up = left_event(&panel, NSEventType::LeftMouseUp, NSPoint::new(20.0, 20.0));
    host.mouseDown(&panel_down);
    host.mouseUp(&panel_up);
    pump(100);
    assert_eq!(
        BOTTOM_LEFT_PRESSES.load(Ordering::SeqCst),
        0,
        "closed PopupPanel event must not map panel-local (20, 20) to main-window bottom-left"
    );

    // 2. An event belonging to a completely unrelated NSWindow must also be
    //    ignored rather than mapped into `root`'s bottom-left corner.
    // SAFETY: created and retained on the main thread until closed below.
    let foreign = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(900.0, 200.0), NSSize::new(200.0, 100.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: retained window lives until closed below.
    unsafe { foreign.setReleasedWhenClosed(false) };
    let foreign_down = left_event(&foreign, NSEventType::LeftMouseDown, NSPoint::new(20.0, 20.0));
    let foreign_up = left_event(&foreign, NSEventType::LeftMouseUp, NSPoint::new(20.0, 20.0));
    root.mouseDown(&foreign_down);
    root.mouseUp(&foreign_up);
    pump(100);
    assert_eq!(
        BOTTOM_LEFT_PRESSES.load(Ordering::SeqCst),
        0,
        "unrelated NSWindow event must not map into main-window bottom-left"
    );

    // 3. Sanity check: a genuine click at `(20, 20)` in `window`'s own
    //    coordinates DOES press the `bottom-left` button.
    let real_down = left_event(&window, NSEventType::LeftMouseDown, NSPoint::new(20.0, 20.0));
    let real_up = left_event(&window, NSEventType::LeftMouseUp, NSPoint::new(20.0, 20.0));
    root.mouseDown(&real_down);
    root.mouseUp(&real_up);
    until("real bottom-left click fires", || {
        BOTTOM_LEFT_PRESSES.load(Ordering::SeqCst) == 1
    });

    foreign.close();
    app_view.stop();
    window.close();
}
