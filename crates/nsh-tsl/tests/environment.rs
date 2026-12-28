//! The environment's accessors on ts-lite (`horizontalSizeClass`,
//! `screenReaderEnabled`, `lifecycle`, `inputModality`, `colorScheme`
//! with `setColorScheme`), `appInfo()` and `split`.

use nsh_core::{
    EventKind, EventPayload, Op, Prop,
    platform::{Appearance, InputModality},
};

fn take(app: &mut nsh_tsl::App) -> Vec<Op> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops
}

fn text(ops: &[Op]) -> Vec<String> {
    ops.iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .flat_map(|t| t.lines().map(str::to_owned).collect::<Vec<_>>())
        .collect()
}

#[test]
fn environment_accessors() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/environment.tsx"
    )
    .replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_tsl::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let ops = take(&mut app);
    let lines = text(&ops);
    assert_eq!(lines[1], "reader false active null", "{lines:?}");
    assert_eq!(lines[2], "scheme light");
    assert_eq!(lines[3], "app null true");
    assert_eq!(lines[4], "split 1 true x a,c b");
    assert_eq!(lines[5], "bad TypeError");
    assert!(lines[0].starts_with("size "), "{lines:?}");
    assert_eq!(lines[6], "ran 1 light");

    app.set_input_modality(InputModality::Keyboard);
    assert_eq!(text(&take(&mut app))[1], "reader false active keyboard");

    let env = nsh_core::platform::Environment {
        screen_reader: true,
        ..Default::default()
    };
    app.set_environment(&env);
    let lines = text(&take(&mut app));
    assert!(lines[1].starts_with("reader true"));
    // What reads only the appearance did not run for the others' changes.
    assert_eq!(lines.len(), 6, "{lines:?}");

    let press = ops
        .iter()
        .find_map(|op| match op {
            Op::Listen {
                id,
                event: EventKind::Press,
                enabled: true,
            } => Some(*id),
            _ => None,
        })
        .expect("a pressable");
    app.dispatch_event(press, EventKind::Press, &EventPayload::None);
    let ops = take(&mut app);
    assert!(
        ops.iter().any(|op| matches!(
            op,
            Op::SetProp {
                prop: Prop::Appearance(Appearance::Dark),
                ..
            }
        )),
        "{ops:?}"
    );
    assert_eq!(text(&ops)[2], "scheme dark");
    assert_eq!(text(&ops)[6], "ran 2 dark");
}
