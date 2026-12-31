//! `host` on nshs: the embedding app's launch parameters and events.
//! (The calls and posts are the core's: nsh-engine's tests.)

use std::{cell::RefCell, rc::Rc};

use nsh_core::{JsonValue, Op, host_channel::HostBridge};
use serde_json::json;

/// An embedding app.
struct Bridge;

impl HostBridge for Bridge {
    fn params(&self) -> JsonValue {
        json!({ "user": "ada" })
    }

    fn call(&self, _: u64, name: &str, _: JsonValue) -> Result<(), String> {
        panic!("{name}: the core calls, not the runtime")
    }

    fn post(&self, name: &str, _: JsonValue) {
        panic!("{name}: the core posts, not the runtime")
    }
}

fn texts(app: &mut nsh_nshs::App) -> Vec<String> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops.into_iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

#[test]
fn params_and_events() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path = format!("{}/tests/fixtures/host.tsx", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let bridge = Rc::new(Bridge);
    let errors = Rc::new(RefCell::new(Vec::<String>::new()));
    let log = errors.clone();
    let mut app = match nsh_nshs::App::start_options(
        &path,
        &source,
        nsh_nshs::Options {
            host: Some(bridge),
            on_error: Some(Rc::new(move |e: &str| log.borrow_mut().push(e.to_owned()))),
            ..Default::default()
        },
    ) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let first = texts(&mut app);
    assert!(first.contains(&"user ada true".to_owned()), "{first:?}");
    app.host_event("message", json!({ "text": "hi" }));
    assert_eq!(texts(&mut app), ["got hi", "again hi"]);
    assert!(errors.borrow()[0].starts_with("Error: a listener's own"));

    // Kept until its listener is added (by the `listen` event's).
    app.host_event("late", json!("kept"));
    assert!(texts(&mut app).is_empty());
    app.host_event("listen", JsonValue::Null);
    assert_eq!(texts(&mut app), ["late kept"]);
}
