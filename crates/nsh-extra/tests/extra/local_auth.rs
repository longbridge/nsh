//! `LocalAuth`'s fake (`"nsh-extra/local_auth"`) in headless apps:
//! nothing confirms the user until the test enrolls the device, then each
//! prompt is answered as the test says.

use nsh_core::prelude::*;
use nsh_engine::EngineConfig;
use nsh_extra::local_auth::{self, AuthRequest};
use nsh_testing::Headless;
use serde_json::json;

const FAKE: &str = "nsh-extra/local_auth";

/// Asks the user to confirm when pressed and shows how it ended.
#[component]
fn Locked() -> impl IntoElement {
    let shown = signal(String::from("locked"));
    let unlock = move |_: &()| {
        drop(spawn(async move {
            let request = AuthRequest::new("Unlock your notes").cancel_label("Not now");
            shown.set(match local_auth::authenticate(request).await {
                Ok(()) => format!("unlocked with {}", local_auth::biometry().await.as_str()),
                Err(failure) => failure.as_str().to_owned(),
            });
        }));
    };
    view()
        .child(text(move || shown.get()))
        .child(text("Unlock").on_press(unlock))
}

#[test]
fn a_test_enrolls_and_answers() {
    let config = EngineConfig {
        ui_sets: vec![nsh_extra::registry()],
        ..EngineConfig::new(nsh_testing::windowed_root::<Locked>())
    };
    let mut app = Headless::start(config).expect("the engine starts");
    app.first_render().expect("the app renders");

    app.press("Unlock").unwrap();
    app.wait_for("text:not-available").unwrap();
    app.call_fake(FAKE, "enroll", &[json!("face")]).unwrap();
    app.press("Unlock").unwrap();
    app.wait_for("text:unlocked with face").unwrap();
    app.call_fake(FAKE, "answer", &[json!("cancelled")])
        .unwrap();
    app.press("Unlock").unwrap();
    app.wait_for("text:cancelled").unwrap();
    let asked = json!({
        "reason": "Unlock your notes",
        "deviceCredential": true,
        "cancelLabel": "Not now",
    });
    assert_eq!(
        app.call_fake(FAKE, "requests", &[]).unwrap(),
        json!([asked, asked, asked])
    );
}
