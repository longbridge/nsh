//! What a dialog covers is out of a client's reach.

use std::{
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, Instant},
};

use nsh_core::{
    element::{Root, input},
    prelude::*,
};
use nsh_platform_macos::{
    AppOptions, AppView,
    objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained, runtime::AnyObject, sel},
    objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSObjectNSAccessibility, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSArray, NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
};

/// Whether the dialog is open: set here, read on the engine's thread.
static OPEN: AtomicBool = AtomicBool::new(false);

#[component]
fn Screen() -> impl IntoElement {
    let open = signal(false);
    set_interval(Duration::from_millis(10), move || {
        open.set(OPEN.load(Relaxed))
    });
    let field = |label: &'static str| input().label(label).w(px(160.)).h(px(24.));
    view()
        .size_full()
        .child(view().label("Page").w(px(160.)).h(px(24.)).on_press(|| {}))
        .child(field("Name"))
        .child(field("Notes").multiline(true))
        .child(text("Before the dialog"))
        .child(when(open, move || {
            nsh_base::dialog()
                .label("Rename")
                .child(text("In the dialog"))
                .child(field("New name"))
        }))
}

/// The accessibility elements below `element`, each named by its role and its
/// label or its text.
fn gather(element: &AnyObject, out: &mut Vec<(String, Retained<AnyObject>)>) {
    // SAFETY: an accessibility child implements NSAccessibility.
    let children: Option<Retained<NSArray>> = unsafe { msg_send![element, accessibilityChildren] };
    for child in children.iter().flat_map(|c| c.iter()) {
        out.push((name(&child), child.clone()));
        gather(&child, out);
    }
}

fn name(element: &AnyObject) -> String {
    let string = |value: Option<Retained<AnyObject>>| {
        let value = value.and_then(|v| v.downcast::<NSString>().ok());
        value.map_or_else(String::new, |s| s.to_string())
    };
    // SAFETY: as in `gather`.
    let [role, label, value] = unsafe {
        [
            msg_send![element, accessibilityRole],
            msg_send![element, accessibilityLabel],
            msg_send![element, accessibilityValue],
        ]
    }
    .map(string);
    format!("{role} {}", if label.is_empty() { value } else { label })
}

/// Whether a client may give `element` the keyboard focus.
fn takes_focus(element: &AnyObject) -> bool {
    // SAFETY: as in `gather`.
    unsafe { msg_send![element, isAccessibilitySelectorAllowed: sel!(setAccessibilityFocused:)] }
}

/// Waits until `read` answers `expected`.
fn until(read: impl Fn() -> Vec<String>, expected: &[&str]) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while read() != expected && Instant::now() < deadline {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.02));
    }
    assert_eq!(read(), expected);
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    let _application = NSApplication::sharedApplication(mtm);
    // SAFETY: ordinary AppKit window, kept alive until the app stops.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(40., 30.), NSSize::new(300., 300.)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    let app = AppView::new(
        mtm,
        AppOptions {
            size: (300, 300),
            ..Default::default()
        },
    );
    window.setContentView(Some(&app.view()));
    crate::test_window::show_background(&window);
    app.load(Root::of::<Screen>().into());
    let elements = || {
        let mut out = Vec::new();
        gather(&app.view(), &mut out);
        out
    };
    let names = || -> Vec<String> { elements().into_iter().map(|(name, _)| name).collect() };
    let page = [
        "AXButton Page",
        "AXTextField Name",
        "AXScrollArea ",
        "AXTextArea Notes",
        "AXStaticText Before the dialog",
    ];
    until(names, &page);
    let before = elements();
    let focusable = |before: &[(String, Retained<AnyObject>)]| -> Vec<String> {
        let taken = before.iter().filter(|(_, e)| takes_focus(e));
        taken.map(|(name, _)| name.clone()).collect()
    };
    assert_eq!(focusable(&before), page[..4]);
    // SAFETY: as in `gather`.
    let button: NSRect = unsafe { msg_send![&*before[0].1, accessibilityFrame] };
    let over_button = || {
        let middle = NSPoint::new(
            button.origin.x + button.size.width / 2.,
            button.origin.y + button.size.height / 2.,
        );
        name(&window.accessibilityHitTest(middle).expect("an element"))
    };
    assert_eq!(over_button(), page[0]);

    OPEN.store(true, Relaxed);
    let dialog = [
        "AXGroup Rename",
        "AXStaticText In the dialog",
        "AXTextField New name",
    ];
    until(names, &dialog);
    assert!(!page.contains(&&*over_button()), "{}", over_button());
    // Those a client still has from before.
    let stale = focusable(&before);
    assert!(stale.is_empty(), "{stale:?}");

    OPEN.store(false, Relaxed);
    until(names, &page);
    assert_eq!(focusable(&before), page[..4]);
    app.stop();
    window.close();
    println!("accessibility behind a dialog: ok");
}
