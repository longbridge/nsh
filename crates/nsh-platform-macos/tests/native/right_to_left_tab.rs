//! Tab goes through a row from its first item to its last whichever way it is
//! laid out: a plain row and one that scrolls sideways, laid out left to
//! right, right to left (its first items are furthest right) or the way the
//! app is, and a list laid out right to left. A row that turns around as it
//! shows goes the other way from then on. The right-to-left list scrolls each
//! item that gets the focus into view. The order is AppKit's, read from
//! the window's first responder in a real `AppView`, Tab sent as AppKit sends
//! the key.
//!
//! `NSH_RIGHT_TO_LEFT_TAB_CHECK_ONLY=1` runs this check alone. After
//! `--ignored`, `-AppleTextDirection YES -NSForceRightToLeftWritingDirection
//! YES` makes AppKit's direction right to left, as on a Mac in such a
//! language, and `-AppleLanguages "(ar)"` the app's: they differ where an app
//! has no localization of its own.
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

/// Whether the rows `T` and `U` are laid out right to left.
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
    let plain = |name: &'static str| {
        (1..=3).fold(
            view().flex_row().w(px(300.0)).h(px(28.0)),
            move |row, at| row.child(stop(format!("{name}{at}"))),
        )
    };
    let turning = move || {
        if turned.get() {
            LayoutDirection::Rtl
        } else {
            LayoutDirection::Ltr
        }
    };
    view()
        .size_full()
        .p(px(12.0))
        .gap(px(6.0))
        .child(row("L").direction(LayoutDirection::Ltr))
        .child(row("R").direction(LayoutDirection::Rtl))
        .child(row("T").direction(turning))
        // `P` takes its direction from the view around it, `N` from the app.
        .child(
            view()
                .direction(LayoutDirection::Rtl)
                .gap(px(6.0))
                .child(plain("P"))
                .child(plain("Q").direction(LayoutDirection::Ltr)),
        )
        .child(plain("U").direction(turning))
        .child(plain("N"))
        .child(
            list(3, |at| stop(format!("M{}", at.index() + 1)))
                .horizontal()
                .estimated_item_size(px(60.0))
                .direction(LayoutDirection::Rtl)
                .test_id("M")
                // Less than its three items: Tab scrolls it.
                .w(px(150.0))
                .h(px(28.0)),
        )
        // Lists that are not mirrored: `G` has two rows of two, `H` scrolls
        // with the view around it. Their items go from the left also right to
        // left, what an item holds from the right.
        .child(
            view().direction(LayoutDirection::Rtl).child(
                list(4, |at| {
                    let name = format!("G{}", at.index() + 1);
                    view()
                        .flex_row()
                        .child(stop(format!("{name}a")))
                        .child(stop(format!("{name}b")))
                })
                .columns(2)
                .estimated_item_size(px(28.0))
                .w(px(300.0))
                .h(px(56.0)),
            ),
        )
        .child(
            scroll()
                .horizontal()
                .direction(LayoutDirection::Rtl)
                .w(px(300.0))
                .h(px(28.0))
                .child(
                    list(3, |at| stop(format!("H{}", at.index() + 1)))
                        .horizontal()
                        .viewport(nsh_core::ListViewport::Parent)
                        .estimated_item_size(px(60.0))
                        .h(px(28.0)),
                ),
        )
}

pub(super) fn find(view: &NSView, id: &str) -> Option<Retained<NSView>> {
    if view
        .accessibilityIdentifier()
        .is_some_and(|v| v.to_string() == id)
    {
        return Some(view.retain());
    }
    view.subviews().iter().find_map(|v| find(&v, id))
}

/// The test id of the stop that has the focus.
pub(super) fn focused(window: &NSWindow) -> Option<String> {
    let view = window.firstResponder()?.downcast::<NSView>().ok()?;
    view.accessibilityIdentifier()
        .map(|id| id.to_string())
        .filter(|id| !id.is_empty())
}

/// Tab (or Shift+Tab), sent to the window as AppKit sends the key.
pub(super) fn tab(window: &NSWindow, backward: bool) {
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

pub(super) fn pump(ms: u64) {
    NSRunLoop::currentRunLoop()
        .runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(ms as f64 / 1000.0));
}

pub(super) fn until(what: &str, mut done: impl FnMut() -> bool) {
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
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(360.0, 440.0)),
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
            size: (360, 440),
            ..Default::default()
        },
    );
    let root = view.view();
    window.setContentView(Some(&root));
    TURNED.store(false, Ordering::SeqCst);
    view.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    until("the page mounts", || {
        ["M3", "G4b", "H3"]
            .iter()
            .all(|id| find(&root, id).is_some())
    });
    pump(100);

    // From the first stop through the others and around to it.
    let walk = |backward: bool| -> String {
        let first = find(&root, "L1").unwrap();
        assert!(window.makeFirstResponder(Some(&first)));
        let ids: Vec<_> = (0..35)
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
    until("the rows turn around", || {
        x("T1") > x("T3") && x("U1") > x("U3")
    });
    let turned = orders();

    // Its third item is past the list's left edge.
    let place = |id| {
        let view = find(&root, id).unwrap();
        let rect = view.convertRect_toView(view.bounds(), None);
        (rect.origin.x, rect.origin.x + rect.size.width)
    };
    assert!(window.makeFirstResponder(Some(&find(&root, "M1").unwrap())));
    for id in ["M2", "M3"] {
        tab(&window, false);
        assert_eq!(focused(&window).as_deref(), Some(id));
        let shows = || {
            let ((left, right), (start, end)) = (place(id), place("M"));
            left >= start - 0.5 && right <= end + 0.5
        };
        // In long turns: a locked Mac gives an animation few frames, and none
        // in turns of a few milliseconds.
        let shown = (0..20).any(|_| {
            pump(250);
            shows()
        });
        assert!(shown, "the list never showed {id} whole");
        // Where it comes to rest, not on its way past.
        pump(500);
        assert!(shows(), "{id} rests out of view");
    }
    window.close();

    // The same both times: the first item comes first either way.
    let expected = [
        "L2 L3 R1 R2 R3 T1 T2 T3 P1 P2 P3 Q1 Q2 Q3 U1 U2 U3 N1 N2 N3 M1 M2 M3 \
         G1a G1b G2a G2b G3a G3b G4a G4b H1 H2 H3 L1",
        "H3 H2 H1 G4b G4a G3b G3a G2b G2a G1b G1a \
         M3 M2 M1 N3 N2 N1 U3 U2 U1 Q3 Q2 Q1 P3 P2 P1 T3 T2 T1 R3 R2 R1 L3 L2 L1",
    ];
    assert_eq!(open, expected, "Tab and Shift+Tab");
    assert_eq!(
        turned, expected,
        "Tab and Shift+Tab, the rows turned around"
    );
    println!("right to left tab: ok");
}
