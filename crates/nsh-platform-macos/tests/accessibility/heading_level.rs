//! What a client reads of headings: one with an `accessibilityLevel` has the
//! level as its value, a number, as WebKit's and Chromium's do, and its text as
//! its label; one without keeps its text as its value.

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use nsh_core::{AccessibilityValue, element::Root, prelude::*};
use nsh_platform_macos::{
    AppOptions, AppView,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained, runtime::AnyObject},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSNumber, NSPoint, NSRect, NSRunLoop, NSSize, NSString},
};

/// The role and level the heading `changing` has, one after another.
const STEPS: [(AccessibilityRole, u32); 7] = [
    (AccessibilityRole::Header, 2),
    (AccessibilityRole::Header, 4),
    (AccessibilityRole::Header, 0),
    (AccessibilityRole::Header, 1),
    (AccessibilityRole::Text, 1),
    (AccessibilityRole::Header, 1),
    (AccessibilityRole::None, 0),
];

/// The test sets it to move `changing` on.
static STEP: AtomicUsize = AtomicUsize::new(0);

#[component]
fn Screen() -> impl IntoElement {
    let step = signal(0);
    set_interval(Duration::from_millis(20), move || {
        let wanted = STEP.load(Ordering::SeqCst);
        if step.get_untracked() != wanted {
            step.set(wanted);
        }
    });
    let heading = |id: &'static str, name: &'static str| {
        text(name).test_id(id).role(AccessibilityRole::Header)
    };
    let files = || {
        Some(AccessibilityValue {
            text: Some("3 files".into()),
            ..Default::default()
        })
    };
    view()
        .child(heading("h1", "Overview").accessibility_level(1))
        .child(heading("h3", "Details").accessibility_level(3))
        .child(heading("no-level", "Plain"))
        .child(
            heading("labelled", "Shown")
                .label("Read")
                .accessibility_level(2),
        )
        .child(
            heading("own-value", "Downloads")
                .accessibility_level(2)
                .accessibility_value(files()),
        )
        .child(heading("own-value-no-level", "Downloads").accessibility_value(files()))
        // As an accordion's: the heading holds its text.
        .child(
            view()
                .test_id("holds-text")
                .role(AccessibilityRole::Header)
                .accessibility_level(3)
                .child(text("Shipping").test_id("held")),
        )
        // One element, named by its content.
        .child(
            view()
                .test_id("folds")
                .role(AccessibilityRole::Header)
                .accessible(true)
                .accessibility_level(3)
                .accessibility_value(files())
                .child(text("Returns")),
        )
        .child(
            text("Changing")
                .test_id("changing")
                .role(move || STEPS[step.get()].0)
                .accessibility_level(move || STEPS[step.get()].1),
        )
        .child(nsh_base::text_view().markdown(
            "# One\n\nBody\n\n### Three with [a link](https://nsh.dev)\n\n###### Six\n\nUnder\n---\n",
        ))
}

/// The role, label and value of an element; a value that is a number starts
/// with `#`.
type Read = (String, Option<String>, Option<String>);

fn read(element: &NSView) -> Read {
    let value: Option<Retained<AnyObject>> = element.accessibilityValue();
    let value = value.map(|value| match value.downcast::<NSNumber>() {
        Ok(number) => format!("#{number}"),
        Err(value) => value.downcast::<NSString>().unwrap().to_string(),
    });
    (
        element
            .accessibilityRole()
            .map_or(String::new(), |r| r.to_string()),
        element.accessibilityLabel().map(|l| l.to_string()),
        value,
    )
}

fn expected(role: &str, label: Option<&str>, value: Option<&str>) -> Read {
    (role.into(), label.map(Into::into), value.map(Into::into))
}

/// The elements under `view`, in the order a client goes through them.
fn elements(view: &NSView, out: &mut Vec<Retained<NSView>>) {
    for child in view.accessibilityChildren().iter().flatten() {
        if let Ok(child) = child.downcast::<NSView>() {
            out.push(child.retain());
            elements(&child, out);
        }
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
        elements(&root, &mut out);
        out
    };
    let find = |id: &str| {
        all().into_iter().find(|e| {
            e.accessibilityIdentifier()
                .is_some_and(|i| i.to_string() == id)
        })
    };
    // A document's headings have no identifier.
    let document = || -> Vec<Read> {
        all()
            .iter()
            .filter(|e| e.accessibilityIdentifier().is_none())
            .map(|e| read(e))
            .filter(|(role, ..)| role == "AXHeading")
            .collect()
    };
    until("the headings", || {
        find("changing").is_some() && document().len() == 4
    });

    let of = |id: &str| read(&find(id).unwrap_or_else(|| panic!("no element {id}")));
    for (id, label, value) in [
        ("h1", Some("Overview"), Some("#1")),
        ("h3", Some("Details"), Some("#3")),
        ("no-level", None, Some("Plain")),
        ("labelled", Some("Read"), Some("#2")),
        ("own-value", Some("Downloads, 3 files"), Some("#2")),
        ("own-value-no-level", None, Some("Downloads, 3 files")),
        ("holds-text", None, Some("#3")),
        ("folds", Some("Returns, 3 files"), Some("#3")),
    ] {
        assert_eq!(of(id), expected("AXHeading", label, value), "{id}");
    }
    assert_eq!(of("held"), expected("AXStaticText", None, Some("Shipping")));

    // Its level and its role change while a client reads it.
    for (step, (role, label, value)) in [
        ("AXHeading", Some("Changing"), Some("#2")),
        ("AXHeading", Some("Changing"), Some("#4")),
        ("AXHeading", None, Some("Changing")),
        ("AXHeading", Some("Changing"), Some("#1")),
        ("AXStaticText", None, Some("Changing")),
        ("AXHeading", Some("Changing"), Some("#1")),
        ("AXStaticText", None, Some("Changing")),
    ]
    .into_iter()
    .enumerate()
    {
        STEP.store(step, Ordering::SeqCst);
        let want = expected(role, label, value);
        until(&format!("step {step}: {want:?}"), || of("changing") == want);
    }

    assert_eq!(
        document(),
        [
            expected("AXHeading", Some("One"), Some("#1")),
            expected("AXHeading", Some("Three with a link"), Some("#3")),
            expected("AXHeading", Some("Six"), Some("#6")),
            expected("AXHeading", Some("Under"), Some("#2")),
        ]
    );

    app.stop();
    window.close();
    println!("accessibility heading level: ok");
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.02));
    }
}
