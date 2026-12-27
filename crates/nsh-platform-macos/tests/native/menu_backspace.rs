//! Menu items of Backspace and of Forward Delete are each chosen by their
//! own key. The keys are `CGEvent`s, which AppKit matches to menu items as
//! it does a keyboard's: an event `keyEventWithType:…` makes with the same
//! characters matches other key equivalents.

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use nsh_core::{
    element::desktop::{MenuItem, set_application_menu},
    prelude::*,
};
use nsh_platform_macos as platform;
use objc2_core_graphics::{CGEvent, CGEventFlags};
use platform::{
    objc2::{MainThreadMarker, MainThreadOnly, rc::Retained},
    objc2_app_kit::{NSApplication, NSBackingStoreType, NSEvent, NSWindow, NSWindowStyleMask},
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};

/// The shortcuts of the items chosen so far.
static CHOSEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Virtual key codes.
const BACKSPACE: u16 = 51;
const FORWARD_DELETE: u16 = 117;

/// The modifiers of the items, as shortcuts and as events have them.
fn modifiers() -> [(&'static str, CGEventFlags); 6] {
    let command = CGEventFlags::MaskCommand;
    [
        ("", CGEventFlags::empty()),
        ("mod+", command),
        ("mod+shift+", command | CGEventFlags::MaskShift),
        ("mod+alt+", command | CGEventFlags::MaskAlternate),
        ("shift+", CGEventFlags::MaskShift),
        ("ctrl+", CGEventFlags::MaskControl),
    ]
}

#[component]
fn Menus() -> impl IntoElement {
    let items: Vec<MenuItem> = modifiers()
        .iter()
        .flat_map(|(held, _)| [format!("{held}backspace"), format!("{held}delete")])
        .map(|shortcut| {
            MenuItem::new(shortcut.clone())
                .shortcut(shortcut.as_str())
                .on_select(move || CHOSEN.lock().unwrap().push(shortcut.clone()))
        })
        .collect();
    set_application_menu(vec![
        MenuItem::submenu("App", []),
        MenuItem::submenu("Backspace keys", items),
    ]);
    view().flex_1()
}

/// The key-down of key `code` as a keyboard's reaches AppKit.
fn key(code: u16, held: CGEventFlags) -> Retained<NSEvent> {
    let event = CGEvent::new_keyboard_event(None, code, true).expect("a key event");
    let mut flags = held;
    if code == FORWARD_DELETE {
        flags |= CGEventFlags::MaskSecondaryFn;
    }
    CGEvent::set_flags(Some(&event), flags);
    NSEvent::eventWithCGEvent(&event).expect("the key as an NSEvent")
}

/// Runs the main run loop until `done` holds, for at most 5 s.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "{what} never happened");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
    }
}

/// Runs after `window_press::run`, which launched the application.
// `AppOptions` is non-exhaustive: its fields are set after `default()`.
#[allow(clippy::field_reassign_with_default)]
pub(super) fn run() {
    CHOSEN.lock().unwrap().clear();
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    let saved_menu = app.mainMenu();
    // SAFETY: The window is created on the process main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::new(700.0, 300.0), NSSize::new(300.0, 200.0)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: This scope retains the window until after it closes.
    unsafe {
        window.setReleasedWhenClosed(false);
    }
    let mut options = platform::AppOptions::default();
    options.size = (300, 200);
    let surface = platform::AppView::new(mtm, options);
    window.setContentView(Some(&surface.view()));
    surface.load(platform::App::Rust(platform::Root::of::<Menus>()));
    until("the app's menu", || {
        app.mainMenu().is_some_and(|menu| {
            menu.itemArray()
                .iter()
                .any(|item| item.title().to_string() == "Backspace keys")
        })
    });

    let menu = app.mainMenu().expect("the app's menu bar");
    let mut pressed = Vec::new();
    let mut untaken = Vec::new();
    for (held, flags) in modifiers() {
        for (name, code) in [("backspace", BACKSPACE), ("delete", FORWARD_DELETE)] {
            let shortcut = format!("{held}{name}");
            if menu.performKeyEquivalent(&key(code, flags)) {
                pressed.push(shortcut);
            } else {
                untaken.push(shortcut);
            }
        }
    }
    assert!(untaken.is_empty(), "keys no item took: {untaken:?}");
    until("every choice", || {
        CHOSEN.lock().unwrap().len() >= pressed.len()
    });
    assert_eq!(*CHOSEN.lock().unwrap(), pressed, "each key's own item");

    println!("menu backspace: Backspace and Forward Delete each choose their own item");
    surface.stop();
    app.setMainMenu(saved_menu.as_deref());
    window.close();
}
