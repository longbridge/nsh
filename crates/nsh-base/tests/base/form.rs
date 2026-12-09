//! `Form`, `Field` and `Fieldset`: a submit shows every field's error, moves
//! the keyboard focus to the first field in error and reports its name, or
//! reports the values by name; the field hands its control its name, the
//! line that describes it and `invalid`; a mode shows errors on blur; a
//! disabled fieldset's fields are neither checked nor reported; the submit
//! button is busy while the app sends.

use nsh_base::{
    ValidationMode, field, field_control, field_description, field_error, field_label, fieldset,
    form, form_submit, input,
};
use nsh_core::{JsonValue, Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

fn start<C: Component<Props = ()>>() -> Headless {
    let mut app = Headless::start(EngineConfig {
        viewport: Size::new(px(390.0), px(844.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<C>())
    })
    .unwrap();
    app.first_render().unwrap();
    app
}

/// A text field of the form: its value in `value`, `required`, its input
/// noting in `log` when it takes the focus.
fn text_field(
    name: &'static str,
    label: &'static str,
    value: Signal<String>,
    log: Signal<String>,
) -> impl IntoElement {
    field()
        .name(name)
        .label(label)
        .value(move || JsonValue::String(value.get()))
        .required(true)
        .required_message(format!("{label} is required"))
        .child(field_label().child(text(label)))
        .child(
            field_control().children(
                input()
                    .test_id(name)
                    .value(value)
                    .on_change(move |text: &str| value.set(text.to_owned()))
                    .on_focus(move |_: &()| log.update(|l| *l = format!("{l} {name}"))),
            ),
        )
        .child(field_description().child(text(format!("Your {label}"))))
        .child(field_error())
}

#[component]
fn SignUp() -> impl IntoElement {
    let name = signal(String::new());
    let email = signal(String::new());
    let city = signal(String::from("Lisbon"));
    let log = signal(String::from("focus"));
    let outcome = signal(String::new());
    let submitting = signal(false);
    view()
        .child(text(move || log.get()))
        .child(text(move || format!("outcome:{}", outcome.get())))
        .child(
            form()
                .submitting(submitting)
                .on_submit(move |values: &JsonValue| outcome.set(values.to_string()))
                .on_invalid(move |names: &Vec<SharedString>| {
                    let names: Vec<&str> = names.iter().map(|n| n.as_ref()).collect();
                    outcome.set(format!("invalid {}", names.join(",")));
                })
                .child(text_field("name", "Name", name, log))
                .child(text_field("email", "Email", email, log))
                .child(
                    fieldset()
                        .disabled(true)
                        .accessibility_label("Address")
                        .child(text_field("city", "City", city, log)),
                )
                .child(form_submit().test_id("save").child("Save")),
        )
        .child(
            view()
                .test_id("send")
                .on_press(move || submitting.set(true))
                .child(text("Send")),
        )
}

#[test]
fn a_submit_with_errors_focuses_the_first_and_names_them() {
    let mut app = start::<SignUp>();
    // No error shows before the first submit, the description describes.
    assert_eq!(app.screen().count("text:Name is required"), Ok(0));
    let screen = app.screen();
    assert!(!screen.accessibility_state("label:Name").unwrap().invalid);
    assert_eq!(
        screen
            .accessibility_description("label:Name")
            .unwrap()
            .as_deref(),
        Some("Your Name"),
    );
    app.press("id:save").unwrap();
    app.wait_for("text:outcome:invalid name,email").unwrap();
    app.wait_for("text:focus name").unwrap();
    app.wait_for("text:Email is required").unwrap();
    let screen = app.screen();
    let state = screen.accessibility_state("label:Name").unwrap();
    assert!(state.invalid, "the control says it is invalid");
    assert_eq!(
        screen
            .accessibility_description("label:Name")
            .unwrap()
            .as_deref(),
        Some("Name is required"),
        "the error describes the control while it shows",
    );
    // The disabled fieldset's field shows nothing and is not checked.
    assert!(!screen.accessibility_state("label:City").unwrap().invalid);
}

#[test]
fn errors_follow_the_value_after_a_submit_and_a_valid_submit_reports_values() {
    let mut app = start::<SignUp>();
    app.press("id:save").unwrap();
    app.wait_for("text:Name is required").unwrap();
    app.type_text("id:name", "Ada").unwrap();
    app.wait_for_gone("text:Name is required", std::time::Duration::from_secs(1))
        .unwrap();
    app.type_text("id:email", "ada@example.com").unwrap();
    app.press("id:save").unwrap();
    // The disabled fieldset's city is left out.
    app.wait_for(r#"text:outcome:{"email":"ada@example.com","name":"Ada"}"#)
        .unwrap();
}

#[test]
fn the_submit_button_is_busy_while_the_app_sends() {
    let mut app = start::<SignUp>();
    app.type_text("id:name", "Ada").unwrap();
    app.type_text("id:email", "ada@example.com").unwrap();
    app.press("id:send").unwrap();
    let state = app.screen().accessibility_state("id:save").unwrap();
    assert!(
        state.busy && state.disabled,
        "busy and disabled while submitting"
    );
    app.press("id:save").unwrap_or(());
    assert_eq!(
        app.screen().count("text:outcome:"),
        Ok(1),
        "no submit while sending"
    );
}

#[component]
fn OnBlur() -> impl IntoElement {
    let name = signal(String::new());
    let other = signal(String::new());
    let log = signal(String::new());
    form()
        .validation_mode(ValidationMode::OnBlur)
        .child(text_field("name", "Name", name, log))
        .child(text_field("other", "Other", other, log))
}

#[test]
fn on_blur_shows_the_error_once_the_control_is_left() {
    let mut app = start::<OnBlur>();
    app.type_text("id:name", "").unwrap();
    assert_eq!(app.screen().count("text:Name is required"), Ok(0));
    // Moving on to the next input leaves the first.
    app.type_text("id:other", "x").unwrap();
    app.wait_for("text:Name is required").unwrap();
    assert_eq!(app.screen().count("text:Other is required"), Ok(0));
}
