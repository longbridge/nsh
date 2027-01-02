//! An app that sets its menu again with only a check mark, a label, an
//! item's `disabled` or its handlers changed keeps the menu bar that is up: the
//! items that differ change, and each runs its newest handler.

use std::{
    cell::Cell,
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

use nsh_core::{
    element::desktop::{MenuItem, set_application_menu},
    prelude::*,
};
use nsh_platform_macos as platform;
use platform::{
    objc2::{MainThreadMarker, MainThreadOnly, rc::Retained},
    objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSMenu, NSMenuItem, NSWindow, NSWindowStyleMask,
    },
    objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize},
};

/// The state of the menu the test asks for.
static ASKED: AtomicU32 = AtomicU32::new(0);
/// The state whose handler ran last.
static RAN: AtomicU32 = AtomicU32::new(u32::MAX);

/// State 1 checks one item, 2 disables another, 3 adds one, 4 renames one.
/// 5 and 6 put an action in the bar itself, each by another name.
fn menu(state: u32) -> Vec<MenuItem> {
    let run = move || RAN.store(state, Ordering::SeqCst);
    let mut items = vec![
        MenuItem::new("Checked").checked(state == 1).on_select(run),
        MenuItem::new(if state == 4 { "Renamed" } else { "Maybe" })
            .disabled(state == 2)
            .on_select(run),
    ];
    if state == 3 {
        items.push(MenuItem::new("Added").on_select(run));
    }
    let mut menus = vec![MenuItem::submenu("App", items)];
    if state >= 5 {
        menus.push(MenuItem::new(format!("Top {state}")).on_select(run));
    }
    menus
}

#[component]
fn Menus() -> impl IntoElement {
    set_application_menu(menu(0));
    let shown = Cell::new(0);
    set_interval(Duration::from_millis(5), move || {
        let asked = ASKED.load(Ordering::SeqCst);
        if asked != shown.replace(asked) {
            set_application_menu(menu(asked));
        }
    });
    view().flex_1()
}

fn item(mtm: MainThreadMarker, title: &str) -> Option<Retained<NSMenuItem>> {
    fn find(menu: &NSMenu, title: &str) -> Option<Retained<NSMenuItem>> {
        menu.itemArray().iter().find_map(|item| {
            if item.title().to_string() == title {
                return Some(item);
            }
            item.submenu().and_then(|sub| find(&sub, title))
        })
    }
    find(&*NSApplication::sharedApplication(mtm).mainMenu()?, title)
}

fn press(item: &NSMenuItem) {
    // SAFETY: the item is in a menu, which outlives the call.
    let menu = unsafe { item.menu() }.expect("the item's menu");
    menu.performActionForItemAtIndex(menu.indexOfItem(item));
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
    window.makeKeyAndOrderFront(None);

    until("the app's menu", || item(mtm, "Checked").is_some());
    let (bar, checked, maybe) = (
        app.mainMenu(),
        item(mtm, "Checked").unwrap(),
        item(mtm, "Maybe").unwrap(),
    );
    let enabled = || {
        // SAFETY: as in `press`.
        unsafe { maybe.menu() }.unwrap().update();
        maybe.isEnabled()
    };
    assert!(enabled());
    ASKED.store(1, Ordering::SeqCst);
    until("the check mark", || {
        item(mtm, "Checked").is_some_and(|item| item.state() == 1)
    });
    assert!(app.mainMenu() == bar, "a check mark made a new menu bar");
    assert!(item(mtm, "Checked").unwrap() == checked);
    press(&checked);
    until("the newest handler", || RAN.load(Ordering::SeqCst) == 1);

    ASKED.store(2, Ordering::SeqCst);
    until("the disabled item", || !enabled());
    assert_eq!(checked.state(), 0);
    ASKED.store(0, Ordering::SeqCst);
    until("the enabled item", enabled);
    press(&maybe);
    until("the handler of an item enabled again", || {
        RAN.load(Ordering::SeqCst) == 0
    });

    ASKED.store(4, Ordering::SeqCst);
    until("the new label", || {
        item(mtm, "Renamed").is_some_and(|item| item == maybe)
    });

    ASKED.store(3, Ordering::SeqCst);
    until("the added item", || item(mtm, "Added").is_some());
    press(&item(mtm, "Added").unwrap());
    until("the added item's handler", || {
        RAN.load(Ordering::SeqCst) == 3
    });

    // `item` finds what the bar shows before the item in its menu.
    for (state, title) in [(5, "Top 5"), (6, "Top 6")] {
        ASKED.store(state, Ordering::SeqCst);
        until("the name in the bar", || {
            item(mtm, title).is_some_and(|item| item.submenu().is_some())
        });
    }

    // Another bar has replaced the app's: the app's comes back whole.
    ASKED.store(0, Ordering::SeqCst);
    until("the first menu again", || item(mtm, "Top 6").is_none());
    app.setMainMenu(Some(&NSMenu::new(mtm)));
    ASKED.store(1, Ordering::SeqCst);
    until("the app's bar over another", || {
        item(mtm, "Checked").is_some_and(|item| item.state() == 1)
    });

    println!("menu update: a changed check mark or handler keeps the menu bar that is up");
    surface.stop();
    app.setMainMenu(saved_menu.as_deref());
    window.close();
}
