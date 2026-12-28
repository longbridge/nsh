//! Moving keyboard focus between a window and one of its overlay popup panels
//! (`PopupPanel`, such as a searchable `Select`'s search input) must not emit a
//! spurious `Window` `onFocusChange(false)` while focus stays inside the window
//! group (#8635). Genuinely losing key status to another window must still emit
//! `onFocusChange(false)`.
//!
//! `NSH_POPUP_FOCUS_BLUR_CHECK_ONLY=1` runs this check alone.

use std::{
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use dispatch2::DispatchQueue;
use nsh_base::{SelectEvent, SelectItem, select};
use nsh_core::{
    element::desktop::{current_window, window},
    prelude::*,
};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType,
        NSEventMask, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString},
};

static OPEN_OWNER: AtomicBool = AtomicBool::new(false);
static OPEN_OTHER: AtomicBool = AtomicBool::new(false);
static SELECT_OPEN: AtomicBool = AtomicBool::new(false);
static FOCUS_EVENTS: Mutex<Vec<bool>> = Mutex::new(Vec::new());

fn record_focus(focused: bool) {
    FOCUS_EVENTS.lock().unwrap().push(focused);
}

fn focus_events() -> Vec<bool> {
    FOCUS_EVENTS.lock().unwrap().clone()
}

fn clear_focus_events() {
    FOCUS_EVENTS.lock().unwrap().clear();
}

#[component]
fn PopupFocusWindows() -> impl IntoElement {
    let open_owner = signal(false);
    let open_other = signal(false);
    let select_open = signal(false);
    set_interval(Duration::from_millis(5), move || {
        let want_owner = OPEN_OWNER.load(Ordering::SeqCst);
        if open_owner.get_untracked() != want_owner {
            open_owner.set(want_owner);
        }
        let want_other = OPEN_OTHER.load(Ordering::SeqCst);
        if open_other.get_untracked() != want_other {
            open_other.set(want_other);
        }
        let want_select = SELECT_OPEN.load(Ordering::SeqCst);
        if select_open.get_untracked() != want_select {
            select_open.set(want_select);
        }
    });
    view()
        .test_id("main-content")
        .flex_1()
        .child(text("Main"))
        .child(
            window()
                .id("popup-owner")
                .title("Popup Owner")
                .open(open_owner)
                .on_open_change(move |e| {
                    if !e.open {
                        OPEN_OWNER.store(false, Ordering::SeqCst);
                        open_owner.set(false);
                    }
                })
                .content(move || {
                    current_window().on_focus_change(record_focus);
                    view()
                        .test_id("owner-content")
                        .size_full()
                        .p(px(20.0))
                        .child(
                            select()
                                .searchable(true)
                                .open(move || Some(select_open.get()))
                                .on_open_change(move |e: &SelectEvent| {
                                    if let SelectEvent::OpenChange(open, _) = *e {
                                        SELECT_OPEN.store(open, Ordering::SeqCst);
                                        select_open.set(open);
                                    }
                                })
                                .items(vec![
                                    SelectItem::new("a", "Alpha"),
                                    SelectItem::new("b", "Beta"),
                                ])
                                .value("a")
                                .trigger(
                                    view()
                                        .test_id("select-trigger")
                                        .w(px(140.0))
                                        .h(px(28.0))
                                        .child(text("Alpha")),
                                ),
                        )
                }),
        )
        .child(
            window()
                .id("popup-other")
                .title("Popup Other")
                .open(open_other)
                .on_open_change(move |e| {
                    if !e.open {
                        OPEN_OTHER.store(false, Ordering::SeqCst);
                        open_other.set(false);
                    }
                })
                .content(|| {
                    view()
                        .test_id("other-content")
                        .flex_1()
                        .child(text("Other"))
                }),
        )
}

fn find_in(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|value| value.to_string() == id)
    {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|child| find_in(&child, id))
}

fn find(mtm: MainThreadMarker, id: &str) -> Option<Retained<NSView>> {
    NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
        .filter(|w| w.isVisible())
        .find_map(|w| find_in(&*w.contentView()?, id))
}

fn panel_of(mtm: MainThreadMarker, owner: &NSWindow) -> Option<Retained<NSWindow>> {
    NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
        .find(|w| w.isVisible() && w.parentWindow().as_deref() == Some(owner))
}

fn pump(app: &NSApplication) {
    // SAFETY: AppKit's immutable default run-loop mode.
    let mode = unsafe { NSDefaultRunLoopMode };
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

fn until(app: &NSApplication, what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(
            Instant::now() < deadline,
            "popup_focus_blur: {what} never happened"
        );
        pump(app);
    }
}

fn settle(app: &NSApplication, seconds: f64) {
    let deadline = Instant::now() + Duration::from_secs_f64(seconds);
    while Instant::now() < deadline {
        pump(app);
    }
}

fn flush_main_queue(app: &NSApplication) {
    let flushed = Arc::new(AtomicBool::new(false));
    let flag = flushed.clone();
    DispatchQueue::main().exec_async(move || {
        flag.store(true, Ordering::SeqCst);
    });
    until(app, "main queue flush", || flushed.load(Ordering::SeqCst));
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app.finishLaunching();
    clear_focus_events();
    OPEN_OWNER.store(false, Ordering::SeqCst);
    OPEN_OTHER.store(false, Ordering::SeqCst);
    SELECT_OPEN.store(false, Ordering::SeqCst);

    // SAFETY: The window is created on the process main thread.
    let main = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(360.0, 240.0)),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe { main.setReleasedWhenClosed(false) };
    main.setTitle(&NSString::from_str("NSH popup focus blur regression"));
    let options = platform::AppOptions {
        size: (360, 240),
        ..Default::default()
    };
    let surface: Rc<platform::AppView> = platform::AppView::new(mtm, options);
    main.setContentView(Some(&surface.view()));
    surface.load(platform::App::Rust(
        platform::Root::of::<PopupFocusWindows>(),
    ));
    main.makeKeyAndOrderFront(None);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    until(&app, "the main window's content", || {
        find(mtm, "main-content").is_some()
    });

    OPEN_OTHER.store(true, Ordering::SeqCst);
    until(&app, "other window", || {
        find(mtm, "other-content").is_some()
    });
    OPEN_OWNER.store(true, Ordering::SeqCst);
    until(&app, "owner window", || {
        find(mtm, "owner-content").is_some()
    });
    let win_other = find(mtm, "other-content").unwrap().window().unwrap();
    let win_owner = find(mtm, "owner-content").unwrap().window().unwrap();
    win_owner.makeKeyAndOrderFront(None);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    if !until_active(&app, &win_owner) {
        println!(
            "popup_focus_blur: skipped, the app is not active (start it from a desktop session)"
        );
        OPEN_OWNER.store(false, Ordering::SeqCst);
        OPEN_OTHER.store(false, Ordering::SeqCst);
        settle(&app, 0.05);
        surface.stop();
        main.close();
        return;
    }
    flush_main_queue(&app);
    settle(&app, 0.1);
    clear_focus_events();

    // 1. Opening a searchable Select auto-focuses the search input inside a
    // child PopupPanel: the owner window must not receive a spurious blur.
    SELECT_OPEN.store(true, Ordering::SeqCst);
    until(&app, "Select popup panel becomes key", || {
        panel_of(mtm, &win_owner).is_some_and(|panel| panel.isKeyWindow())
    });
    let panel = panel_of(mtm, &win_owner).expect("Select popup panel");
    flush_main_queue(&app);
    settle(&app, 0.05);
    assert!(
        focus_events().is_empty(),
        "opening a searchable Select emitted spurious window focus changes: {:?}",
        focus_events()
    );

    // 2. Direct AppKit key transitions between the owner window and its open
    // popup panel (as mouse clicks initiate) must not emit spurious blurs.
    win_owner.makeKeyWindow();
    until(&app, "owner regains key directly", || {
        win_owner.isKeyWindow()
    });
    flush_main_queue(&app);
    panel.makeKeyWindow();
    until(&app, "panel regains key directly", || panel.isKeyWindow());
    flush_main_queue(&app);
    settle(&app, 0.05);
    assert!(
        focus_events().is_empty(),
        "direct key transition between owner and popup panel emitted spurious focus changes: {:?}",
        focus_events()
    );

    // 3. Closing the Select returns key focus from the panel back to the owner:
    // the owner window must still emit no spurious blur.
    SELECT_OPEN.store(false, Ordering::SeqCst);
    until(&app, "Select popup closes and owner stays key", || {
        panel_of(mtm, &win_owner).is_none() && win_owner.isKeyWindow()
    });
    flush_main_queue(&app);
    settle(&app, 0.05);
    assert!(
        focus_events().is_empty(),
        "closing a searchable Select emitted spurious window focus changes: {:?}",
        focus_events()
    );

    // 4. Genuinely losing key focus to another window while a popup panel is
    // open must still report `onFocusChange(false)`.
    SELECT_OPEN.store(true, Ordering::SeqCst);
    until(&app, "Select popup reopens and becomes key", || {
        panel_of(mtm, &win_owner).is_some_and(|p| p.isKeyWindow())
    });
    flush_main_queue(&app);
    settle(&app, 0.05);
    assert!(
        focus_events().is_empty(),
        "reopening searchable Select emitted spurious focus changes: {:?}",
        focus_events()
    );
    win_other.makeKeyWindow();
    until(&app, "other window becomes key", || win_other.isKeyWindow());
    flush_main_queue(&app);
    until(&app, "owner receives real blur event", || {
        focus_events().contains(&false)
    });
    assert_eq!(focus_events(), vec![false]);

    // 5. Reclaiming key on the owner without a popup and then moving key to
    // the other window still reports `true` then `false`.
    SELECT_OPEN.store(false, Ordering::SeqCst);
    until(&app, "Select popup closes", || {
        panel_of(mtm, &win_owner).is_none()
    });
    clear_focus_events();
    win_owner.makeKeyAndOrderFront(None);
    until(&app, "owner regains key", || win_owner.isKeyWindow());
    until(&app, "owner receives focus true", || {
        focus_events() == vec![true]
    });
    win_other.makeKeyAndOrderFront(None);
    until(&app, "owner receives focus false", || {
        focus_events() == vec![true, false]
    });

    OPEN_OWNER.store(false, Ordering::SeqCst);
    OPEN_OTHER.store(false, Ordering::SeqCst);
    settle(&app, 0.1);
    surface.stop();
    main.close();
    println!(
        "popup_focus_blur: owner keeps focused across popup panel key transitions and blurs on real focus loss"
    );
}

fn until_active(app: &NSApplication, window: &NSWindow) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(app.isActive() && window.isKeyWindow()) {
        if Instant::now() >= deadline {
            return false;
        }
        pump(app);
    }
    true
}
