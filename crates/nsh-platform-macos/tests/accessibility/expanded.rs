//! Which elements tell a client that they are expanded or collapsed: those the
//! app says it of, and combo boxes. VoiceOver reads "collapsed" before the
//! role of every other element that answers no.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use nsh_core::{element::Root, prelude::*};
use nsh_platform_macos::{
    AppOptions, AppView,
    objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained, runtime::AnyObject, sel},
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSArray, NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
};

/// The test sets it to give `changing` a state, and to open it.
static COLLAPSIBLE: AtomicBool = AtomicBool::new(false);
static OPEN: AtomicBool = AtomicBool::new(false);

#[component]
fn Screen() -> impl IntoElement {
    let changing = signal(None);
    set_interval(Duration::from_millis(20), move || {
        let open = OPEN.load(Ordering::SeqCst);
        let wanted = COLLAPSIBLE.load(Ordering::SeqCst).then_some(open);
        if changing.get_untracked() != wanted {
            changing.set(wanted);
        }
    });
    let state = |expanded| AccessibilityState {
        expanded,
        ..Default::default()
    };
    let button = move |name: &'static str, expanded| {
        view()
            .role(AccessibilityRole::Button)
            .label(name)
            .accessibility_state(state(expanded))
            .on_press(|| {})
    };
    let item = move |name: &'static str, expanded| {
        view()
            .role(AccessibilityRole::TreeItem)
            .accessibility_state(state(expanded))
            .child(text(name))
    };
    let input = |name: &'static str| nsh_base::input().label(name).h(px(30.));
    scroll().child(
        view()
            .child(text("Title").role(AccessibilityRole::Header))
            .child(
                view()
                    .role(AccessibilityRole::Group)
                    .label("Group")
                    .child(text("Text")),
            )
            .child(button("Save", None))
            .child(button("Closed menu", Some(false)))
            .child(button("Open menu", Some(true)))
            .child(
                view()
                    .role(AccessibilityRole::Tree)
                    .label("Tree")
                    .child(item("Open folder", Some(true)))
                    .child(item("Closed folder", Some(false)))
                    .child(item("File", None)),
            )
            .child(input("Field"))
            .child(
                input("Closed choices")
                    .role(AccessibilityRole::Combobox)
                    .accessibility_state(state(Some(false))),
            )
            .child(
                input("Open choices")
                    .role(AccessibilityRole::Combobox)
                    .accessibility_state(state(Some(true))),
            )
            .child(
                view()
                    .role(AccessibilityRole::Button)
                    .label("Changing")
                    .accessibility_state(move || state(changing.get()))
                    .on_press(|| {}),
            ),
    )
}

/// The name of each element under `element` in the order a client goes through
/// them, its role for one without a name, and the expanded state it tells.
fn states(element: &AnyObject, out: &mut Vec<(String, Option<bool>)>) {
    // SAFETY: a view, or what AppKit lists as its children: both implement
    // NSAccessibility.
    let children: Option<Retained<NSArray>> = unsafe { msg_send![element, accessibilityChildren] };
    for child in children.iter().flatten() {
        let strings: [Option<Retained<AnyObject>>; 3] = unsafe {
            [
                msg_send![&*child, accessibilityLabel],
                msg_send![&*child, accessibilityValue],
                msg_send![&*child, accessibilityRole],
            ]
        };
        let name = strings
            .into_iter()
            .flatten()
            .filter_map(|s| s.downcast::<NSString>().ok())
            .map(|s| s.to_string())
            .find(|s| !s.is_empty());
        let has: bool = unsafe {
            msg_send![&*child, isAccessibilitySelectorAllowed: sel!(isAccessibilityExpanded)]
        };
        let expanded = has.then(|| unsafe { msg_send![&*child, isAccessibilityExpanded] });
        out.push((name.unwrap_or_default(), expanded));
        states(&child, out);
    }
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    let _application = NSApplication::sharedApplication(mtm);
    // SAFETY: ordinary AppKit window, kept alive until the app stops.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(40., 30.), NSSize::new(400., 600.)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    let app = AppView::new(
        mtm,
        AppOptions {
            size: (400, 600),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    crate::test_window::show_background(&window);
    app.load(Root::of::<Screen>().into());
    let root = app.view();

    let all = || {
        let mut out = Vec::new();
        states(&root, &mut out);
        out
    };
    let of = |name: &str| {
        let all = all();
        let found = all.iter().find(|(n, _)| n.contains(name));
        found.unwrap_or_else(|| panic!("no {name} in {all:?}")).1
    };
    until("the screen", || {
        all().iter().any(|(name, _)| name.contains("Changing"))
    });
    let expected = [
        ("AXScrollArea", None),
        ("Title", None),
        ("Group", None),
        ("Text", None),
        ("Save", None),
        ("Closed menu", Some(false)),
        ("Open menu", Some(true)),
        ("Tree", None),
        ("Open folder", Some(true)),
        ("Closed folder", Some(false)),
        ("File", None),
        ("Field", None),
        ("Closed choices", Some(false)),
        ("Open choices", Some(true)),
        ("Changing", None),
    ];
    for (name, expanded) in expected {
        assert_eq!(of(name), expanded, "{name}");
    }

    // It gets the state, changes it and loses it while a client reads it.
    COLLAPSIBLE.store(true, Ordering::SeqCst);
    until("collapsed", || of("Changing") == Some(false));
    OPEN.store(true, Ordering::SeqCst);
    until("expanded", || of("Changing") == Some(true));
    COLLAPSIBLE.store(false, Ordering::SeqCst);
    until("neither", || of("Changing").is_none());

    app.stop();
    window.close();
    println!("accessibility expanded: ok");
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.02));
    }
}
