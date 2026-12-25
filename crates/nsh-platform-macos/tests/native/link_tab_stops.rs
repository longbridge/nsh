//! The links in a text are stops of Tab, as in the headless driver, the TUI
//! and a browser: after their text, in text order, one stop for a link over
//! two lines, none for one that is not `focusable`, disabled or cut away.
//! Return and Space press the link with the focus, a text drawn again keeps
//! it, a dialog and an alert give it back, and a link that goes leaves it to
//! the window's root. The texts are layers of their parents' until Tab comes.
//! Read from the page's own events in a real `AppView`, keys sent as AppKit
//! sends them.
//!
//! `NSH_LINK_TAB_STOPS_CHECK_ONLY=1` runs this check alone.
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

use nsh_base::alert_dialog;
use nsh_core::{ModalAnimation, element::modal, prelude::*};
use nsh_platform_macos::{
    self as platform,
    objc2::{
        MainThreadMarker, MainThreadOnly, Message, msg_send, rc::Retained, runtime::AnyObject,
    },
    objc2_app_kit::{
        NSAccessibility, NSAlertFirstButtonReturn, NSApplication, NSBackingStoreType, NSEvent,
        NSEventModifierFlags, NSEventType, NSView, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSProcessInfo, NSRect, NSRunLoop, NSSize, NSString},
};

/// What the page does next: one of the constants below.
static ACTION: AtomicU8 = AtomicU8::new(0);
/// Writes other words before the links.
const REWRITE: u8 = 1;
/// Takes `guide` out of its text, or puts one there.
const DROP_GUIDE: u8 = 2;
const PUT_GUIDE: u8 = 3;
const DISABLE_TEXT: u8 = 4;
const ENABLE_TEXT: u8 = 5;
const HIDE_TEXT: u8 = 6;
const SHOW_TEXT: u8 = 7;
/// Leaves the first text alone in the window.
const DROP_THE_REST: u8 = 8;
const OPEN_DIALOG: u8 = 9;
const CLOSE_DIALOG: u8 = 10;
const SHOW_ALERT: u8 = 11;
const FOCUS_BEFORE: u8 = 12;

/// What the page's stops heard since the last [`heard`]: `+id` as `id` takes
/// the focus, `-id` as it loses it, `id` as it is pressed.
static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note(event: String) {
    EVENTS.lock().unwrap().push(event);
}

fn heard() -> String {
    std::mem::take(&mut *EVENTS.lock().unwrap()).join(" ")
}

/// `el` as a stop that notes what it hears.
fn noted<E: Interactive>(el: E, id: &'static str) -> E {
    el.on_press(move || note(id.into()))
        .on_focus(move || note(format!("+{id}")))
        .on_blur(move || note(format!("-{id}")))
}

fn stop(id: &'static str) -> View {
    noted(view().test_id(id).h(px(20.0)), id).child(text(id))
}

fn link(id: &'static str, words: &'static str) -> Text {
    noted(text(words), id)
}

#[component]
fn Page() -> impl IntoElement {
    let words = signal("Read the ");
    let guide_there = signal(true);
    let disabled = signal(false);
    let hidden = signal(false);
    let rest = signal(true);
    let dialog = signal(false);
    let before = element_ref();
    set_interval(Duration::from_millis(5), move || {
        match ACTION.swap(0, Ordering::SeqCst) {
            REWRITE => words.set("Before you come to us, read the "),
            DROP_GUIDE => guide_there.set(false),
            PUT_GUIDE => guide_there.set(true),
            DISABLE_TEXT => disabled.set(true),
            ENABLE_TEXT => disabled.set(false),
            HIDE_TEXT => hidden.set(true),
            SHOW_TEXT => hidden.set(false),
            DROP_THE_REST => rest.set(false),
            OPEN_DIALOG => dialog.set(true),
            CLOSE_DIALOG => dialog.set(false),
            SHOW_ALERT => drop(alert_dialog().title("Sure?").action("ok", "OK").show()),
            FOCUS_BEFORE => before.focus(),
            _ => {}
        }
    });
    view()
        .size_full()
        .p(px(12.0))
        .gap(px(6.0))
        .child(when(
            move || rest.get(),
            move || stop("before").element_ref(&before),
        ))
        .child(
            view()
                .style_when(move || hidden.get(), |s| s.hidden())
                .child(
                    text(move || words.get())
                        .w(px(220.0))
                        .disabled(move || disabled.get())
                        .child(when(move || guide_there.get(), || link("guide", "guide")))
                        .child(text(", the "))
                        .child(link("list", "list of papers you have to bring with you"))
                        .child(link("away", ", not this").focusable(false))
                        .child(link("off", ", nor this").disabled(true)),
                ),
        )
        .child(when(
            move || rest.get(),
            || {
                view()
                    .gap(px(6.0))
                    .child(
                        text("One line that has no room at all for the ")
                            .w(px(120.0))
                            .number_of_lines(1u32)
                            .child(link("cut", "link at its end")),
                    )
                    .child(noted(text("All of it, or "), "whole").child(link("inner", "a part")))
                    .child(
                        text("Next to ")
                            .child(link("near", "a link"))
                            .child(text(" "))
                            .child(noted(view().w(px(20.0)).h(px(12.0)), "chip")),
                    )
                    .child(stop("after"))
            },
        ))
        .child(when(
            move || dialog.get(),
            || {
                modal()
                    .animation(ModalAnimation::None)
                    .child(stop("answer"))
            },
        ))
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

/// How many views are in `view`.
fn views(view: &NSView) -> usize {
    view.subviews().iter().map(|v| 1 + views(&v)).sum()
}

/// Presses the key `code` that types `chars`, sent to the window as AppKit
/// sends it.
fn key(window: &NSWindow, code: u16, chars: &str, flags: NSEventModifierFlags) {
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
            code,
        )
        .expect("a key event");
        window.sendEvent(&event);
    }
}

fn pump(ms: u64) {
    NSRunLoop::currentRunLoop()
        .runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(ms as f64 / 1000.0));
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        pump(5);
    }
}

/// The accessibility role of what an assistive technology finds focused.
fn focused_role(window: &NSWindow) -> Option<String> {
    // SAFETY: accessibility getters: the element, and its role, a string.
    let role: Option<Retained<NSString>> = unsafe {
        let focused: Option<Retained<AnyObject>> = msg_send![window, accessibilityFocusedUIElement];
        msg_send![&*focused?, accessibilityRole]
    };
    role.map(|role| role.to_string())
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().expect("the checks run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    // SAFETY: a plain titled window, released by its owner.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(320.0, 320.0)),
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
            size: (320, 320),
            ..Default::default()
        },
    );
    let root = view.view();
    window.setContentView(Some(&root));
    view.load(platform::App::Rust(platform::Root::of::<Page>()));
    window.makeKeyAndOrderFront(None);
    until("the page mounts", || find(&root, "after").is_some());
    pump(100);
    let without_tab = views(&root);

    let act = |action: u8| {
        ACTION.store(action, Ordering::SeqCst);
        pump(100);
        heard()
    };
    let tab = |times: usize| {
        for _ in 0..times {
            key(&window, 48, "\t", NSEventModifierFlags::empty());
            pump(30);
        }
        heard()
    };
    let back = |times: usize| {
        for _ in 0..times {
            key(&window, 48, "\u{19}", NSEventModifierFlags::Shift);
            pump(30);
        }
        heard()
    };
    let press = |code: u16, chars: &str| {
        key(&window, code, chars, NSEventModifierFlags::empty());
        pump(30);
        heard()
    };

    // Through all of them, and back.
    assert_eq!(
        tab(8),
        "+before -before +guide -guide +list -list +whole -whole +inner -inner +near -near \
         +chip -chip +after"
    );
    assert!(
        views(&root) > without_tab,
        "a text with links is a layer until Tab comes for them"
    );
    assert_eq!(
        back(7),
        "-after +chip -chip +near -near +inner -inner +whole -whole +list -list +guide -guide \
         +before"
    );

    // Return, the keypad's Enter and Space press it.
    assert_eq!(tab(1), "-before +guide");
    assert_eq!(press(36, "\r"), "guide");
    assert_eq!(press(76, "\u{3}"), "guide");
    assert_eq!(press(49, " "), "guide");
    assert_eq!(focused_role(&window).as_deref(), Some("AXLink"));

    // The text laid out anew keeps the focus where it is.
    assert_eq!(act(REWRITE), "");
    assert_eq!(press(36, "\r"), "guide");
    assert_eq!(tab(1), "-guide +list");

    // A dialog keeps Tab from the links under it and gives the focus back.
    assert_eq!(act(OPEN_DIALOG), "-list +answer");
    assert_eq!(tab(1), "");
    assert_eq!(act(CLOSE_DIALOG), "+list");

    // So does an alert, from where the app moved it meanwhile.
    assert_eq!(act(SHOW_ALERT), "");
    let alert = window.attachedSheet().expect("the alert");
    assert_eq!(act(FOCUS_BEFORE), "-list +before");
    window.endSheet_returnCode(&alert, NSAlertFirstButtonReturn);
    until("the alert gone", || window.attachedSheet().is_none());
    pump(100);
    assert_eq!(heard(), "-before +list");

    // A link that goes hears nothing more, as any view, and leaves the focus
    // to the root: Tab starts over.
    assert_eq!(back(1), "-list +guide");
    assert_eq!(act(DROP_GUIDE), "");
    assert_eq!(press(36, "\r"), "");
    assert_eq!(tab(2), "+before -before +list");
    assert_eq!(act(PUT_GUIDE), "");
    assert_eq!(back(1), "-list +guide");

    // The text out of the keyboard's reach takes its links along.
    assert_eq!(act(DISABLE_TEXT), "-guide");
    assert_eq!(tab(2), "+before -before +whole");
    assert_eq!(act(ENABLE_TEXT), "");
    assert_eq!(back(1), "-whole +list");
    assert_eq!(act(HIDE_TEXT), "-list");
    assert_eq!(tab(2), "+before -before +whole");
    assert_eq!(act(SHOW_TEXT), "");
    assert_eq!(back(1), "-whole +list");

    // The only stops there are: Tab comes around in their text.
    assert_eq!(act(DROP_THE_REST), "");
    assert_eq!(tab(2), "-list +guide -guide +list");
    assert_eq!(back(2), "-list +guide -guide +list");
    assert_eq!(act(DROP_GUIDE), "");
    assert_eq!(tab(1), "", "the only stop keeps the focus");
    assert_eq!(press(36, "\r"), "list");

    window.close();
    println!("link tab stops: ok");
}
