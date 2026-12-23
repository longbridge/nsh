//! nsh's examples on ts-lite, as they are: they compile, render and answer
//! events.

use nsh_core::{EventKind, EventPayload, KeyEvent, Op};

fn start(example: &str) -> nsh_tsl::App {
    let _ = env_logger::builder().is_test(true).try_init();
    let path =
        format!("{}/../../examples/{example}", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    match nsh_tsl::App::start_with(&path, &source, &[nsh_base::registry()], &desktop()) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    }
}

/// A desktop's environment (the examples' platform).
fn desktop() -> nsh_core::platform::Environment {
    nsh_core::platform::Environment {
        os: nsh_core::platform::Os::Windows,
        idiom: nsh_core::platform::Idiom::Desktop,
        ..Default::default()
    }
}

fn texts(ops: &[Op]) -> Vec<String> {
    ops.iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn listened(ops: &[Op], kind: EventKind) -> Vec<u32> {
    ops.iter()
        .filter_map(|op| match op {
            Op::Listen {
                id,
                event,
                enabled: true,
            } if *event == kind => Some(*id),
            _ => None,
        })
        .collect()
}

#[test]
fn keyboard_capture_lists_key_events() {
    let mut app = start("keyboard-capture/App.tsx");
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    let downs = listened(&ops, EventKind::KeyDown);
    assert_eq!(downs.len(), 1, "{ops:#?}");
    let mut key = KeyEvent::default();
    key.key = "a".into();
    key.code = "KeyA".into();
    key.modifiers.shift = true;
    app.dispatch_event(downs[0], EventKind::KeyDown, &EventPayload::Key(key));
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    let texts = texts(&ops);
    assert!(texts.iter().any(|t| t == "down a KeyA shift"), "{ops:#?}");
}

#[test]
fn base_components_render_and_answer() {
    let mut app = start("../crates/nsh-tsl/tests/fixtures/base.tsx");
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    let rust_props: Vec<_> = ops
        .iter()
        .filter_map(|op| match op {
            Op::SetProp {
                id,
                prop: nsh_core::Prop::RustProp(key, _),
            } => Some((*id, *key)),
            _ => None,
        })
        .collect();
    assert!(rust_props.iter().any(|(_, k)| *k == "disabled"), "{ops:#?}");
    let button = rust_props[0].0;
    assert!(
        ops.iter()
            .any(|op| matches!(op, Op::SetListened { host, listened: true } if *host == button)),
        "{ops:#?}"
    );
    assert!(texts(&ops).iter().any(|t| t == "0"), "{ops:#?}");
    for _ in 0..3 {
        app.dispatch_event(
            button,
            EventKind::NativeEvent,
            &EventPayload::Native {
                name: "press".into(),
                data: serde_json::Value::Null,
            },
        );
    }
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    assert!(texts(&ops).iter().any(|t| t == "3"), "{ops:#?}");
    // `disabled` follows the count.
    assert!(
        ops.iter().any(|op| matches!(
            op,
            Op::SetProp {
                prop: nsh_core::Prop::RustProp("disabled", Some(_)),
                ..
            }
        )),
        "{ops:#?}"
    );
}

/// Which examples start (`cargo test -p nsh-tsl --test examples -- --ignored
/// --nocapture`): each one's first errors.
#[test]
#[ignore = "a survey, not a check"]
fn survey() {
    // (Big apps need a deep stack in debug builds.)
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(survey_examples)
        .unwrap()
        .join()
        .unwrap();
}

fn survey_examples() {
    let root = format!("{}/../../examples", env!("CARGO_MANIFEST_DIR"));
    let mut entries: Vec<_> = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.path().join("App.tsx"))
        .filter(|p| p.exists())
        .collect();
    entries.sort();
    let mut started = 0;
    for path in &entries {
        let path = path.to_string_lossy().replace('\\', "/");
        let source = std::fs::read_to_string(&path).unwrap();
        match nsh_tsl::App::start_with(&path, &source, &[nsh_base::registry()], &desktop()) {
            Ok(_) => {
                started += 1;
                println!("ok    {path}");
            }
            Err(e) => {
                let mut first: Vec<_> =
                    e.0.lines()
                        .filter(|l| l.starts_with("error"))
                        .take(4)
                        .collect();
                if first.is_empty() {
                    first = e.0.lines().take(3).collect();
                }
                println!("FAIL  {path}\n      {}", first.join("\n      "));
            }
        }
    }
    println!("{started}/{} examples start", entries.len());
}
