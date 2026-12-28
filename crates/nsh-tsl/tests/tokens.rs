//! `token()` on ts-lite: the app's theme's tokens (the default theme's
//! here), in the appearance shown, read again when it changes.

use nsh_core::{Op, platform::ColorScheme};

fn text(app: &mut nsh_tsl::App) -> Option<String> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops.into_iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text),
            _ => None,
        })
        .next_back()
}

#[test]
fn tokens_follow_the_appearance() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tokens.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_tsl::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let light = text(&mut app).expect("a text");
    let (color, radius) = light.split_once(' ').unwrap();
    assert!(color.starts_with('#') && color.len() == 9, "{light}");
    assert!(radius.parse::<f64>().is_ok(), "{light}");

    let env = nsh_core::platform::Environment {
        color_scheme: ColorScheme::Dark,
        ..Default::default()
    };
    app.set_environment(&env);
    let dark = text(&mut app).expect("a text");
    assert_ne!(dark, light);
}
