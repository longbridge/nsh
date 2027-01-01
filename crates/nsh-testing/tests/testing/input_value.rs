//! A message box that empties its input as it sends, with keys typed before
//! the empty value reaches the input: what was sent is not sent again.

use nsh_core::{
    element::{desktop::window, input},
    keymap::When,
    prelude::*,
};
use nsh_engine::{EngineConfig, Root};
use nsh_testing::Headless;

/// Sends its draft on Return, and empties it.
#[component]
fn MessageBox() -> impl IntoElement {
    let draft = signal(String::new());
    let sent = signal(Vec::<String>::new());
    let send = move || {
        let message = draft.get_untracked();
        draft.set(String::new());
        sent.update(|all| all.push(message));
    };
    let always = KeyOptions {
        when: When::Always,
        ..KeyOptions::default()
    };
    on_key_with("mod+enter", always, move |_| send());
    window().id("main").content(move || {
        view()
            .child(text(move || {
                SharedString::from(format!("sent: {:?}", sent.get()))
            }))
            .child(
                input()
                    .submit_behavior(SubmitBehavior::Submit)
                    .value(move || draft.get())
                    .on_change(move |value: &str| {
                        // Busy: what is typed meanwhile is handled in one turn.
                        if value.ends_with('~') {
                            std::thread::sleep(std::time::Duration::from_millis(150));
                        }
                        draft.set(value.to_owned());
                    })
                    .on_submit(move |_: &str| send())
                    .test_id("box"),
            )
    })
}

/// Takes `steps`, waiting for the app after each: what it says it sent, and
/// what the box holds then.
fn after(steps: &[&str]) -> (String, String) {
    let mut app = Headless::start(EngineConfig::new(Root::of::<MessageBox>())).expect("the app");
    app.wait_for("id:box").expect("the box");
    for keys in steps {
        app.type_text("id:box", keys).expect("typed");
    }
    app.settle();
    let held = app.screen().input_field_text("id:box").unwrap();
    let held = held.unwrap_or_default().to_owned();
    (app.screen().texts()[0].to_owned(), held)
}

#[test]
fn a_key_typed_before_the_box_is_emptied_goes_into_the_next_message() {
    let one_then_two = (r#"sent: ["one", "two"]"#.to_owned(), String::new());
    assert_eq!(after(&["one\n", "two\n"]), one_then_two);
    assert_eq!(after(&["one\nt", "wo\n"]), one_then_two);
    assert_eq!(after(&["one\ntw", "o\n"]), one_then_two);
    // The next Return as well.
    assert_eq!(after(&["one\ntwo\n"]), one_then_two);
    // Nothing more typed: the box holds what is not sent.
    let one = (r#"sent: ["one"]"#.to_owned(), "tw".to_owned());
    assert_eq!(after(&["one\ntw"]), one);
}

#[test]
fn a_busy_app_hears_return_and_the_next_keys_at_once() {
    let sent = |sent: &str| (sent.to_owned(), String::new());
    let one_then_two = sent(r#"sent: ["one~", "two"]"#);
    assert_eq!(after(&["one~\nt", "wo\n"]), one_then_two);
    assert_eq!(after(&["one~\ntwo\n"]), one_then_two);
    // The second Return finds an empty box.
    assert_eq!(after(&["one~\n\n"]), sent(r#"sent: ["one~", ""]"#));
}

#[test]
fn a_key_typed_right_after_a_shortcut_that_sends_goes_into_the_next_message() {
    let mut app = Headless::start(EngineConfig::new(Root::of::<MessageBox>())).expect("the app");
    app.wait_for("id:box").expect("the box");
    app.type_text("id:box", "one").expect("typed");
    app.press_keys(&["mod+enter", "t"]).expect("pressed");
    assert_eq!(app.screen().texts()[0], r#"sent: ["one"]"#);
    let held = app.screen().input_field_text("id:box").unwrap();
    assert_eq!(held.as_deref(), Some("t"));
}

#[test]
fn a_message_typed_over_the_one_just_sent_is_sent_whole() {
    for (first, next) in [("hello", "help"), ("a", "apple"), ("hello", "word")] {
        let mut app = Headless::start(EngineConfig::new(Root::of::<MessageBox>())).expect("app");
        app.wait_for("id:box").expect("the box");
        app.type_text("id:box", first).expect("typed");
        let next_keys: Vec<String> = next.chars().map(String::from).collect();
        let mut keys = vec!["mod+a", "enter"];
        keys.extend(next_keys.iter().map(String::as_str));
        keys.push("enter");
        app.press_keys(&keys).expect("pressed");
        app.settle();
        let sent = format!("sent: {:?}", [first, next]);
        assert_eq!(app.screen().texts()[0], sent);
    }
}
