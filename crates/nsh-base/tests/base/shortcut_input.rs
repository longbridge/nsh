//! `ShortcutInput`: focused, the next key with its modifiers is its value
//! and the app's own shortcut for that key does not run; modifiers alone
//! change nothing, Backspace clears, Escape stops recording.

use std::sync::{
    Mutex,
    atomic::{AtomicU32, Ordering},
};

use nsh_base::shortcut_input;
use nsh_core::{
    Size,
    platform::{Idiom, Os},
    prelude::*,
};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

// The engine runs the app on a thread of its own.
static CHANGES: Mutex<Vec<String>> = Mutex::new(Vec::new());
static FIRED: AtomicU32 = AtomicU32::new(0);

#[component]
fn Recorder() -> impl IntoElement {
    on_key("ctrl+k", |_| {
        FIRED.fetch_add(1, Ordering::SeqCst);
    });
    on_key("ctrl+shift+t", |_| {
        FIRED.fetch_add(1, Ordering::SeqCst);
    });
    view().child(
        shortcut_input()
            .test_id("recorder")
            .h(px(40.0))
            .placeholder("Record")
            .accessibility_label("New Tab")
            .on_change(|value: &SharedString| CHANGES.lock().unwrap().push(value.to_string())),
    )
}

fn changes() -> Vec<String> {
    CHANGES.lock().unwrap().clone()
}

#[test]
fn records_the_next_keystroke_instead_of_running_its_shortcut() {
    let mut config = EngineConfig {
        viewport: Size::new(px(800.0), px(600.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<Recorder>())
    };
    // Keys reach focused views on the desktops.
    config.environment.os = Os::Linux;
    config.environment.idiom = Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    assert!(app.shows("Record"));

    app.press_key("tab").unwrap();
    app.press_key("ctrl+shift+t").unwrap();
    app.press_key("f11").unwrap();
    app.press_key("ctrl+k").unwrap();
    assert_eq!(changes(), ["ctrl+shift+t", "f11", "ctrl+k"]);
    assert_eq!(
        FIRED.load(Ordering::SeqCst),
        0,
        "the app's shortcuts stay quiet"
    );
    assert!(app.shows("Ctrl+K"), "{:?}", app.screen().texts());

    app.press_key("backspace").unwrap();
    assert_eq!(changes().last().map(String::as_str), Some(""));
    assert!(app.shows("Record"));

    // Escape ends the recording: the shortcut runs again.
    app.press_key("escape").unwrap();
    app.press_key("ctrl+k").unwrap();
    assert_eq!(changes().len(), 4);
    assert_eq!(FIRED.load(Ordering::SeqCst), 1);
}
