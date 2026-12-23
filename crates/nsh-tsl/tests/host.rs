//! `host` on ts-lite: the embedding app's launch parameters, calls, posts
//! and events through a [`HostBridge`].

use std::{cell::RefCell, rc::Rc};

use nsh_core::{JsonValue, Op, host_channel::HostBridge, platform::Environment};
use serde_json::json;

/// An embedding app that records what the app sends; it handles `time`
/// only.
#[derive(Default)]
struct Bridge {
    calls: RefCell<Vec<(u64, String, JsonValue)>>,
    posts: RefCell<Vec<(String, JsonValue)>>,
}

impl HostBridge for Bridge {
    fn params(&self) -> JsonValue {
        json!({ "user": "ada" })
    }

    fn call(&self, id: u64, name: &str, data: JsonValue) -> Result<(), String> {
        if name != "time" {
            return Err(format!("no handler of \"{name}\""));
        }
        self.calls.borrow_mut().push((id, name.to_owned(), data));
        Ok(())
    }

    fn post(&self, name: &str, data: JsonValue) {
        self.posts.borrow_mut().push((name.to_owned(), data));
    }
}

fn texts(app: &mut nsh_tsl::App) -> Vec<String> {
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
fn calls_posts_params_and_events() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path = format!("{}/tests/fixtures/host.tsx", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let bridge = Rc::new(Bridge::default());
    let mut app = match nsh_tsl::App::start_with_host(
        &path,
        &source,
        &[],
        &Environment::default(),
        Some(bridge.clone()),
    ) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let first = texts(&mut app);
    assert!(first.contains(&"user ada true".to_owned()), "{first:?}");
    assert!(
        first.contains(&"rejected no handler of \"missing\"".to_owned()),
        "{first:?}"
    );
    assert_eq!(
        *bridge.posts.borrow(),
        vec![("ready".to_owned(), json!({ "user": "ada" }))]
    );
    let (id, name, data) = bridge.calls.borrow()[0].clone();
    assert_eq!((name.as_str(), data), ("time", json!({ "zone": "utc" })));

    app.host_reply(id, Ok(json!({ "time": "12:00" })));
    assert_eq!(texts(&mut app), ["time 12:00"]);

    app.host_event("message", json!({ "text": "hi" }));
    assert_eq!(texts(&mut app), ["got hi"]);

    // Kept until its listener is added (by the `listen` event's).
    app.host_event("late", json!("kept"));
    assert!(texts(&mut app).is_empty());
    app.host_event("listen", JsonValue::Null);
    assert_eq!(texts(&mut app), ["late kept"]);
}
