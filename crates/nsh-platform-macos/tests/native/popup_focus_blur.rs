//! Moving keyboard focus between a window and one of its overlay popup panels
//! (`PopupPanel`, such as a searchable `Select`'s search input) must not emit a
//! spurious `Window` `onFocusChange(false)` while focus stays inside the window
//! group, even if another state report fires mid-transition (#8635). Genuinely
//! losing key status to another window must still emit `onFocusChange(false)`
//! before the other window's `onFocusChange(true)`.
//!
//! `NSH_POPUP_FOCUS_BLUR_CHECK_ONLY=1` runs this check alone.

use std::{
    cell::Cell,
    ptr::NonNull,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use nsh_base::{SelectEvent, SelectItem, input, select};
use nsh_core::{
    element::desktop::{current_window, window},
    prelude::*,
};
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType,
        NSEventMask, NSTextField, NSTextView, NSView, NSWindow, NSWindowDidBecomeKeyNotification,
        NSWindowDidChangeOcclusionStateNotification, NSWindowDidResignKeyNotification,
        NSWindowStyleMask,
    },
    objc2_foundation::{
        NSDate, NSDefaultRunLoopMode, NSNotification, NSNotificationCenter, NSPoint, NSRect,
        NSSize, NSString,
    },
};

static SYNCED: AtomicBool = AtomicBool::new(false);
static FOCUS_EVENTS: Mutex<Vec<(&'static str, bool)>> = Mutex::new(Vec::new());

fn listen(who: &'static str) {
    current_window().on_focus_change(move |focused| {
        FOCUS_EVENTS.lock().unwrap().push((who, focused));
    });
}

fn listen_for_sync() {
    on_host_event("sync", |_| SYNCED.store(true, Ordering::SeqCst));
}

fn take_events() -> Vec<(&'static str, bool)> {
    std::mem::take(&mut *FOCUS_EVENTS.lock().unwrap())
}

fn searchable(event: &'static str) -> impl IntoElement {
    let open = signal(false);
    let pinned = signal(false);
    on_host_event(event, move |data| open.set(data.as_bool().unwrap()));
    on_host_event("pin-select", move |data| {
        pinned.set(data.as_bool().unwrap())
    });
    select()
        .searchable(true)
        .open(move || Some(open.get()))
        .on_open_change(move |e: &SelectEvent| {
            if let SelectEvent::OpenChange(value, _) = *e
                && !pinned.get_untracked()
            {
                open.set(value);
            }
        })
        .items(vec![
            SelectItem::new("a", "Alpha"),
            SelectItem::new("b", "Beta"),
        ])
        .value("a")
        .trigger(view().w(px(140.0)).h(px(28.0)).child(text("Alpha")))
}

#[component]
fn Sibling() -> impl IntoElement {
    listen_for_sync();
    listen("sibling");
    view().test_id("sibling-content").child(text("Sibling"))
}

#[component]
fn PopupFocusWindows() -> impl IntoElement {
    listen_for_sync();
    listen("main");
    let open_owner = signal(false);
    let open_other = signal(false);
    on_host_event("owner", move |data| open_owner.set(data.as_bool().unwrap()));
    on_host_event("other", move |data| open_other.set(data.as_bool().unwrap()));
    view()
        .test_id("main-content")
        .flex_1()
        .child(searchable("main-select"))
        .child(
            window()
                .id("popup-owner")
                .title("Popup Owner")
                .open(open_owner)
                .on_open_change(move |e| open_owner.set(e.open))
                .content(|| {
                    listen("owner");
                    view()
                        .test_id("owner-content")
                        .size_full()
                        .p(px(20.0))
                        .child(input().test_id("owner-field").w(px(160.0)).h(px(32.0)))
                        .child(searchable("select"))
                }),
        )
        .child(
            window()
                .id("popup-other")
                .title("Popup Other")
                .open(open_other)
                .on_open_change(move |e| open_other.set(e.open))
                .content(|| {
                    listen("other");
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

// The main queue settles deferred resignations. The host event travels behind
// their window events on the same engine queue. Only one sync is in flight.
fn sync(app: &NSApplication, surface: &platform::AppView) {
    let flushed = Arc::new(AtomicBool::new(false));
    let flag = flushed.clone();
    DispatchQueue::main().exec_async(move || flag.store(true, Ordering::SeqCst));
    until(app, "main queue flush", || flushed.load(Ordering::SeqCst));
    SYNCED.store(false, Ordering::SeqCst);
    surface.host().send("sync", true.into()).unwrap();
    until(app, "engine acknowledgement", || {
        SYNCED.load(Ordering::SeqCst)
    });
}

// Install before or after the window watch. During the move post a nested
// state notification either in the gap or on a key gain.
fn probe(watched: &NSWindow, owner: &NSWindow, name: &NSString) -> impl FnOnce(&NSWindow) + use<> {
    let center = NSNotificationCenter::defaultCenter();
    let armed = Rc::new(Cell::new(false));
    let fired = Rc::new(Cell::new(false));
    // SAFETY: immutable AppKit notification constant.
    let gain = name == unsafe { NSWindowDidBecomeKeyNotification };
    let block = RcBlock::new({
        let armed = armed.clone();
        let fired = fired.clone();
        let watched = watched.retain();
        let owner = owner.retain();

        move |_: NonNull<NSNotification>| {
            if !armed.get() {
                return;
            }
            let expected = if gain {
                watched.isKeyWindow()
            } else {
                !owner.isKeyWindow()
                    && !panel_of(MainThreadMarker::from(&*owner), &owner)
                        .is_some_and(|panel| panel.isKeyWindow())
            };
            if expected {
                // SAFETY: immutable notification name and a retained owner.
                unsafe {
                    NSNotificationCenter::defaultCenter().postNotificationName_object(
                        NSWindowDidChangeOcclusionStateNotification,
                        Some(&*owner),
                    );
                }
                fired.set(true);
            }
        }
    });
    // SAFETY: synchronous on the main thread, removed after the move.
    let observer = unsafe {
        center.addObserverForName_object_queue_usingBlock(Some(name), Some(watched), None, &block)
    };
    move |destination| {
        armed.set(true);
        destination.makeKeyWindow();
        // SAFETY: the token is from this center.
        unsafe { center.removeObserver(observer.as_ref()) };
        assert!(fired.get(), "missed the nested occlusion report");
    }
}

fn host_window(mtm: MainThreadMarker) -> Retained<NSWindow> {
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(360.0, 240.0)),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: The caller retains the window until after it closes.
    unsafe { window.setReleasedWhenClosed(false) };
    window
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app.finishLaunching();
    take_events();

    let main = host_window(mtm);
    main.setTitle(&NSString::from_str("NSH popup focus blur regression"));
    let options = platform::AppOptions {
        size: (360, 240),
        ..Default::default()
    };
    let surface: Rc<platform::AppView> = platform::AppView::new(mtm, options);
    // The embedding host can already have its own observer when NSH attaches.
    // SAFETY: immutable AppKit notification constants.
    let (gain, resign) = unsafe {
        (
            NSWindowDidBecomeKeyNotification,
            NSWindowDidResignKeyNotification,
        )
    };
    let gain_main = probe(&main, &main, gain);
    let leave_main = probe(&main, &main, resign);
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

    let host = surface.host();
    host.send("other", true.into()).unwrap();
    until(&app, "other window", || {
        find(mtm, "other-content").is_some()
    });
    host.send("owner", true.into()).unwrap();
    until(&app, "owner window", || {
        find(mtm, "owner-content").is_some()
    });
    let win_other = find(mtm, "other-content").unwrap().window().unwrap();
    let win_owner = find(mtm, "owner-content").unwrap().window().unwrap();
    win_owner.makeKeyAndOrderFront(None);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    until(&app, "active desktop session", || app.isActive());
    until(&app, "owner takes key", || win_owner.isKeyWindow());
    sync(&app, &surface);
    take_events();

    let open = |window: &NSWindow, name: &str| {
        host.send(name, true.into()).unwrap();
        until(&app, "search input takes key", || {
            panel_of(mtm, window).is_some_and(|panel| panel.isKeyWindow())
        });
        sync(&app, &surface);
        panel_of(mtm, window).expect("Select popup panel")
    };
    let close = |window: &NSWindow, name: &str| {
        host.send(name, false.into()).unwrap();
        until(&app, "Select popup closes", || {
            panel_of(mtm, window).is_none()
        });
        sync(&app, &surface);
    };

    let panel = open(&win_owner, "select");
    assert_eq!(take_events(), [], "opening a searchable Select");
    probe(&panel, &win_owner, resign)(&win_owner);
    sync(&app, &surface);
    assert!(win_owner.isKeyWindow());
    assert_eq!(take_events(), [], "panel to owner during resignKeyWindow");
    probe(&win_owner, &win_owner, resign)(&panel);
    sync(&app, &surface);
    assert!(panel.isKeyWindow());
    assert_eq!(take_events(), [], "owner to panel with a nested report");
    close(&win_owner, "select");
    assert!(win_owner.isKeyWindow());
    assert_eq!(take_events(), [], "closing the focused panel");

    // Transfer to another window, first from the panel, then from its owner.
    for from_panel in [true, false] {
        open(&win_owner, "select");
        if !from_panel {
            win_owner.makeKeyWindow();
            sync(&app, &surface);
            assert!(win_owner.isKeyWindow() && panel_of(mtm, &win_owner).is_some());
        }
        assert_eq!(
            take_events(),
            [],
            "preparing transfer from panel={from_panel}"
        );
        win_other.makeKeyWindow();
        sync(&app, &surface);
        assert_eq!(take_events(), [("owner", false), ("other", true)]);
        close(&win_owner, "select");
        win_owner.makeKeyAndOrderFront(None);
        sync(&app, &surface);
        assert_eq!(take_events(), [("other", false), ("owner", true)]);
    }

    // A normal window without a popup still reports both directions in order.
    win_other.makeKeyAndOrderFront(None);
    sync(&app, &surface);
    assert_eq!(take_events(), [("owner", false), ("other", true)]);
    win_owner.makeKeyWindow();
    sync(&app, &surface);
    assert_eq!(take_events(), [("other", false), ("owner", true)]);

    // The search field gets focus while another window has the keyboard.
    for press in [false, true] {
        win_other.makeKeyAndOrderFront(None);
        sync(&app, &surface);
        assert_eq!(take_events(), [("owner", false), ("other", true)]);
        host.send("pin-select", press.into()).unwrap();
        host.send("select", true.into()).unwrap();
        until(&app, "search input focused in the background", || {
            panel_of(mtm, &win_owner)
                .and_then(|panel| panel.firstResponder())
                .is_some_and(|r| {
                    r.downcast_ref::<NSTextField>().is_some()
                        || r.downcast_ref::<NSTextView>().is_some()
                })
        });
        let panel = panel_of(mtm, &win_owner).unwrap();
        assert!(win_other.isKeyWindow());
        assert_eq!(take_events(), []);
        if press {
            // The press itself brings the owner forward. Closing the panel
            // would return the keyboard too, so keep it open.
            let field = find(mtm, "owner-field").unwrap();
            assert!(app.isActive() && win_other.isKeyWindow());
            assert_eq!(field.window().as_deref(), Some(&*win_owner));
            super::blur_focus::click(&app, &win_owner, &field, 20.0, 16.0);
            sync(&app, &surface);
            assert!(super::blur_focus::focused_in(&win_owner, &field));
            assert!(panel.isVisible());
            assert!(
                win_owner.isKeyWindow(),
                "the pressed input lost the keyboard"
            );
            assert_eq!(take_events(), [("other", false), ("owner", true)]);
        } else {
            win_owner.makeKeyAndOrderFront(None);
            sync(&app, &surface);
            assert!(panel.isKeyWindow(), "the search field can't receive typing");
            assert_eq!(take_events(), [("other", false), ("owner", true)]);
            win_owner.makeKeyWindow();
            sync(&app, &surface);
            assert!(win_owner.isKeyWindow(), "the panel took the keyboard twice");
        }
        close(&win_owner, "select");
        assert_eq!(take_events(), []);
    }
    host.send("pin-select", false.into()).unwrap();

    // The host's observer may cause a report before NSH gets DidBecomeKey.
    open(&win_owner, "select");
    gain_main(&main);
    sync(&app, &surface);
    assert_eq!(take_events(), [("owner", false), ("main", true)]);
    close(&win_owner, "select");

    // Reverse the registration order of the owner-to-panel probe above.
    let panel = open(&main, "main-select");
    main.makeKeyWindow();
    leave_main(&panel);
    sync(&app, &surface);
    assert!(panel.isKeyWindow());
    assert_eq!(take_events(), [], "host observer registered before NSH");
    close(&main, "main-select");

    // Two surfaces observe one host. Both keep focus throughout the transfer
    // and both must hear the eventual loss, even when the panel held key.
    let sibling = platform::AppView::new(mtm, platform::AppOptions::default());
    let subview = sibling.view();
    subview.setFrame(NSRect::new(
        NSPoint::new(220.0, 100.0),
        NSSize::new(100.0, 50.0),
    ));
    main.contentView().unwrap().addSubview(&subview);
    sibling.load(platform::App::Rust(platform::Root::of::<Sibling>()));
    until(&app, "second AppView", || {
        find(mtm, "sibling-content").is_some()
    });
    sync(&app, &sibling);
    assert!(main.isKeyWindow());
    take_events();
    open(&main, "main-select");
    sync(&app, &sibling);
    assert_eq!(take_events(), [], "shared host to panel");
    win_other.makeKeyWindow();
    sync(&app, &surface);
    sync(&app, &sibling);
    let lost = take_events();
    assert_eq!(lost.len(), 3, "{lost:?}");
    assert!(lost.contains(&("sibling", false)), "{lost:?}");
    assert_eq!(
        lost.into_iter()
            .filter(|e| e.0 != "sibling")
            .collect::<Vec<_>>(),
        [("main", false), ("other", true)]
    );
    close(&main, "main-select");
    // No NSH observer on the destination. Leave and reclaim key in one turn,
    // then really leave. Only the final queued check should report a loss.
    let outside = host_window(mtm);
    main.makeKeyWindow();
    sync(&app, &surface);
    sync(&app, &sibling);
    take_events();
    let panel = open(&main, "main-select");
    main.makeKeyWindow();
    panel.makeKeyWindow();
    outside.makeKeyAndOrderFront(None);
    assert!(outside.isKeyWindow());
    // One of the two watches disappears before the deferred report runs.
    sibling.stop();
    subview.removeFromSuperview();
    sync(&app, &surface);
    assert_eq!(take_events(), [("main", false)], "unobserved destination");
    close(&main, "main-select");
    outside.close();
    surface.stop();
    main.close();
    println!("popup_focus_blur: nested reports, shared host and loss before gain passed");
}
