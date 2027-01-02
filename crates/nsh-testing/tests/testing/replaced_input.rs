//! An input an app replaces with a new one while the user types: what is typed
//! before the new one has the focus is typed in it (#9627).

use nsh_core::{
    element::{desktop::window, input},
    keymap::When,
    prelude::*,
};
use nsh_engine::{EngineConfig, Root};
use nsh_testing::Headless;

/// A draft, in an input made again for each pane. A shortcut stands for
/// whatever makes the app move it.
fn panes(shared: bool) -> impl IntoElement {
    let draft = signal(String::new());
    let other = signal(String::new());
    let pane = signal(1u32);
    let always = KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
    };
    on_key_with("mod+s", always, move |_| pane.update(|n| *n += 1));
    window().id("main").content(move || {
        view()
            .child(text(move || {
                SharedString::from(format!("{}|{}", draft.get(), other.get()))
            }))
            .child(dynamic(move || {
                let number = pane.get();
                let value = if shared || number == 1 { draft } else { other };
                input()
                    .key(number.to_string())
                    .auto_focus(true)
                    .value(move || value.get())
                    .on_change(move |text: &str| value.set(text.to_owned()))
                    .test_id("box")
            }))
    })
}

/// The same draft in each pane.
#[component]
fn Moved() -> impl IntoElement {
    panes(true)
}

/// Another field in the next pane.
#[component]
fn Next() -> impl IntoElement {
    panes(false)
}

/// Types `1`, then `keys` before the app handles the first of them: what the
/// app holds, and what the input shows.
fn typed(root: Root, keys: &[&str]) -> (String, String) {
    let mut app = Headless::start(EngineConfig::new(root)).expect("the app");
    app.wait_for("id:box").expect("the box");
    app.type_text("id:box", "1").expect("typed");
    app.press_keys(keys).expect("pressed");
    app.settle();
    let shown = app.screen().input_field_text("id:box").unwrap();
    let shown = shown.unwrap_or_default().to_owned();
    (app.screen().texts()[0].to_owned(), shown)
}

fn held(app: &str, shown: &str) -> (String, String) {
    (app.to_owned(), shown.to_owned())
}

#[test]
fn keys_typed_as_the_input_is_replaced_are_kept() {
    let moved = Root::of::<Moved>;
    assert_eq!(typed(moved(), &["mod+s", "2"]), held("12|", "12"));
    assert_eq!(typed(moved(), &["mod+s", "2", "3"]), held("123|", "123"));
    assert_eq!(typed(moved(), &["mod+s", "backspace"]), held("|", ""));
    assert_eq!(
        typed(moved(), &["mod+s", "2", "mod+s", "3"]),
        held("123|", "123")
    );
}

#[test]
fn keys_typed_ahead_go_to_the_next_field() {
    let next = Root::of::<Next>;
    assert_eq!(typed(next(), &["mod+s", "2"]), held("1|2", "2"));
    assert_eq!(typed(next(), &["mod+s", "2", "3"]), held("1|23", "23"));
}
