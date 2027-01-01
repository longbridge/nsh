//! Single-line inputs set their explicit `spellCheck` on the window's shared
//! AppKit field editor and restore its saved AppKit state once for an unset
//! field, preserving a change made from AppKit's context menu. `autoCorrect`
//! off turns the editor's corrections off for that field alone.
//!
//! `NSH_INPUT_SPELLING_CHECK_ONLY=1` runs this check alone.

use std::time::{Duration, Instant};

use nsh_base::input;
use nsh_core::prelude::*;
use nsh_platform_macos::{
    self as platform,
    objc2::{MainThreadMarker, MainThreadOnly, Message, rc::Retained},
    objc2_app_kit::{
        NSAccessibility, NSApplication, NSBackingStoreType, NSTextField, NSTextView, NSView,
        NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};

const FIELDS: [&str; 5] = ["unset", "on", "off", "auto-correct-off", "password"];

#[component]
fn Page() -> impl IntoElement {
    let field = |id| input().test_id(id).w(px(200.0)).h(px(28.0)).p(px(6.0));
    view()
        .size_full()
        .p(px(12.0))
        .gap(px(6.0))
        .child(field("unset"))
        .child(field("on").spell_check(true))
        .child(field("off").spell_check(false))
        .child(field("auto-correct-off").auto_correct(false))
        .child(field("password").spell_check(true).masked(true))
}

fn find(view: &NSView, matches: &dyn Fn(&NSView) -> bool) -> Option<Retained<NSView>> {
    if matches(view) {
        return Some(view.retain());
    }
    view.subviews()
        .iter()
        .find_map(|child| find(&child, matches))
}

fn field(root: &NSView, id: &str) -> Option<Retained<NSTextField>> {
    let input = find(root, &|v| {
        v.accessibilityIdentifier()
            .is_some_and(|s| s.to_string() == id)
    })?;
    find(&input, &|v| {
        v.downcast_ref::<NSTextField>().is_some() && !v.isHiddenOrHasHiddenAncestor()
    })?
    .downcast::<NSTextField>()
    .ok()
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
    }
}

fn focus(window: &NSWindow, root: &NSView, id: &str) -> Retained<NSTextField> {
    let field = field(root, id).unwrap();
    assert!(window.makeFirstResponder(Some(&field)));
    until(&format!("{id} edits"), || field.currentEditor().is_some());
    field
}

fn spelling(field: &NSTextField) -> bool {
    field
        .currentEditor()
        .unwrap()
        .downcast::<NSTextView>()
        .unwrap()
        .isContinuousSpellCheckingEnabled()
}

fn set_spelling(field: &NSTextField, enabled: bool) {
    field
        .currentEditor()
        .unwrap()
        .downcast::<NSTextView>()
        .unwrap()
        .setContinuousSpellCheckingEnabled(enabled);
}

/// Automatic spelling correction, smart quotes, smart dashes and text
/// replacement.
fn corrections(field: &NSTextField) -> [bool; 4] {
    let editor = field
        .currentEditor()
        .unwrap()
        .downcast::<NSTextView>()
        .unwrap();
    [
        editor.isAutomaticSpellingCorrectionEnabled(),
        editor.isAutomaticQuoteSubstitutionEnabled(),
        editor.isAutomaticDashSubstitutionEnabled(),
        editor.isAutomaticTextReplacementEnabled(),
    ]
}

fn set_corrections(field: &NSTextField, enabled: bool) {
    let editor = field
        .currentEditor()
        .unwrap()
        .downcast::<NSTextView>()
        .unwrap();
    editor.setAutomaticSpellingCorrectionEnabled(enabled);
    editor.setAutomaticQuoteSubstitutionEnabled(enabled);
    editor.setAutomaticDashSubstitutionEnabled(enabled);
    editor.setAutomaticTextReplacementEnabled(enabled);
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    // SAFETY: a plain titled window, released by its owner.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(320.0, 280.0)),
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
            size: (320, 280),
            ..Default::default()
        },
    );
    let root = view.view();
    window.setContentView(Some(&root));
    view.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    app.activate();
    until("the inputs mount", || {
        FIELDS.into_iter().all(|id| field(&root, id).is_some())
    });

    let unset = focus(&window, &root, "unset");
    let appkit_default = spelling(&unset);
    // Check Spelling While Typing from AppKit's context menu.
    let toggled = !appkit_default;
    set_spelling(&unset, toggled);
    let on = focus(&window, &root, "on");
    assert!(spelling(&on), "explicit spellCheck on is not applied");
    let unset = focus(&window, &root, "unset");
    assert_eq!(
        spelling(&unset),
        toggled,
        "an unset field lost AppKit's context-menu spelling setting"
    );
    let off = focus(&window, &root, "off");
    assert!(!spelling(&off), "explicit spellCheck off is not applied");
    let unset = focus(&window, &root, "unset");
    assert_eq!(
        spelling(&unset),
        toggled,
        "an unset field inherited spellCheck off"
    );
    let auto_correct_off = focus(&window, &root, "auto-correct-off");
    assert_eq!(
        spelling(&auto_correct_off),
        toggled,
        "unset single-line spellCheck must not follow autoCorrect"
    );
    // Toggling again while unset updates the value the next override saves.
    set_spelling(&auto_correct_off, appkit_default);
    let password = focus(&window, &root, "password");
    assert!(!spelling(&password), "a password must never check spelling");
    let unset = focus(&window, &root, "unset");
    assert_eq!(
        spelling(&unset),
        appkit_default,
        "an unset field did not restore AppKit's latest state after a password"
    );
    let on = focus(&window, &root, "on");
    assert!(
        spelling(&on),
        "explicit spellCheck on did not return after a password"
    );
    let unset = focus(&window, &root, "unset");
    assert_eq!(
        spelling(&unset),
        appkit_default,
        "an unset field inherited spellCheck on"
    );
    // The user's own corrections, in every field but the one that refuses them.
    set_corrections(&unset, true);
    let auto_correct_off = focus(&window, &root, "auto-correct-off");
    assert_eq!(
        corrections(&auto_correct_off),
        [false; 4],
        "autoCorrect off left AppKit's corrections on"
    );
    let unset = focus(&window, &root, "unset");
    assert_eq!(
        corrections(&unset),
        [true; 4],
        "a field did not get AppKit's corrections back"
    );
    println!("input_spelling: ok");
    window.close();
}
