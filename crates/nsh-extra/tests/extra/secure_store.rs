//! `SecureStore`'s fake (`"nsh-extra/secure_store"`) in headless apps:
//! the app's items kept in memory, through the module's whole path (its
//! checks, the blocking threads), and listed for the test.

use nsh_core::prelude::*;
use nsh_engine::EngineConfig;
use nsh_extra::secure_store;
use nsh_testing::Headless;
use serde_json::json;

const FAKE: &str = "nsh-extra/secure_store";

/// Saves a token, reads it back and deletes it when pressed.
#[component]
fn Vault() -> impl IntoElement {
    let shown = signal(String::from("nothing"));
    let save = move |_: &()| {
        drop(spawn(async move {
            let result = async {
                secure_store::set_item("token", "s3cret").await?;
                let read = secure_store::get_item("token").await?;
                secure_store::delete_item("token").await?;
                let gone = secure_store::get_item("token").await?;
                Ok::<_, secure_store::SecureStoreError>(format!(
                    "{} then {}",
                    read.unwrap_or_default(),
                    gone.is_none()
                ))
            };
            shown.set(match result.await {
                Ok(text) => text,
                Err(error) => error.code.unwrap_or(error.message),
            });
        }));
    };
    let keep = move |_: &()| {
        drop(spawn(async move {
            let kept = secure_store::set_item("refresh", "r1").await;
            let bad = secure_store::set_item("not a key", "v").await;
            shown.set(format!("kept {} bad {}", kept.is_ok(), bad.is_err()));
        }));
    };
    view()
        .child(text(move || shown.get()))
        .child(text("Save").on_press(save))
        .child(text("Keep").on_press(keep))
}

fn start() -> Headless {
    let config = EngineConfig {
        ui_sets: vec![nsh_extra::registry()],
        ..EngineConfig::new(nsh_testing::windowed_root::<Vault>())
    };
    let mut app = Headless::start(config).expect("the engine starts");
    app.first_render().expect("the app renders");
    app
}

#[test]
fn the_fake_keeps_the_apps_items() {
    let mut app = start();
    app.press("Save").unwrap();
    app.wait_for("text:s3cret then true").unwrap();
    app.press("Keep").unwrap();
    app.wait_for("text:kept true bad true").unwrap();
    assert_eq!(
        app.call_fake(FAKE, "items", &[]).unwrap(),
        json!({ "refresh": "r1" })
    );
}

#[test]
fn a_platform_without_a_store_refuses() {
    let mut app = start();
    app.call_fake(FAKE, "unavailable", &[]).unwrap();
    app.press("Save").unwrap();
    app.wait_for("text:ERR_FEATURE_UNAVAILABLE_ON_PLATFORM")
        .unwrap();
}
