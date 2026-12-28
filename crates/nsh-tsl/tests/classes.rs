//! UI sets' classes on ts-lite: instances held in Rust by id, their members
//! called with JSON arguments, functions Rust posts to, `async` members
//! answered through the core.

use nsh_core::{
    Op,
    element::{JsEvent, RustCall},
    platform::Environment,
    prelude::*,
};

/// A count kept in Rust.
#[class]
pub struct Tally {
    count: f64,
    label: String,
    listeners: Vec<Callback<f64>>,
}

#[class]
impl Tally {
    /// A tally from `start` (0 when left out).
    pub fn new(start: Option<f64>) -> Self {
        Tally {
            count: start.unwrap_or(0.0),
            label: String::new(),
            listeners: Vec::new(),
        }
    }

    /// A tally from its count as text.
    pub fn parse(text: String) -> Result<Tally, String> {
        let count = text
            .trim()
            .parse()
            .map_err(|_| format!("not a count: {text:?}"))?;
        Ok(Tally::new(Some(count)))
    }

    /// The count.
    #[getter]
    pub fn count(&self) -> f64 {
        self.count
    }

    /// The label.
    #[getter]
    pub fn label(&self) -> String {
        self.label.clone()
    }

    /// Sets the label.
    #[setter]
    pub fn set_label(&mut self, label: String) {
        self.label = label;
    }

    /// Adds `by`.
    pub fn add(&mut self, by: f64) -> f64 {
        self.count += by;
        for l in &self.listeners {
            l.post(self.count);
        }
        self.count
    }

    /// Moves `by` to `to`.
    pub fn transfer(&mut self, to: &mut Tally, by: f64) -> f64 {
        self.count -= by;
        to.count += by;
        self.count
    }

    /// Itself, as a result.
    pub fn self_again(this: Instance<Self>) -> Instance<Self> {
        this
    }

    /// Calls `listener` after every change.
    pub fn on_change(&mut self, #[args(count)] listener: Callback<f64>) {
        self.listeners.push(listener);
    }

    /// The count, later.
    pub async fn later(this: Instance<Self>) -> f64 {
        this.with(|t| t.count)
    }
}

fn registry() -> Registry {
    let mut registry = Registry::ui_set("test/tally");
    registry.class::<Tally>();
    registry
}

fn take(app: &mut nsh_tsl::App) -> Vec<Op> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops
}

fn texts(ops: &[Op]) -> Vec<String> {
    ops.iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn instances_members_callbacks() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path =
        format!("{}/tests/fixtures/classes.tsx", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app =
        match nsh_tsl::App::start_with(&path, &source, &[registry()], &Environment::default()) {
            Ok(app) => app,
            Err(e) => panic!("{e}"),
        };
    let ops = take(&mut app);
    let shown = texts(&ops);
    assert!(
        shown.contains(&"count 4 main 6 4 TypeError true true".to_owned()),
        "{shown:?}"
    );
    assert!(shown.contains(&"none".to_owned()), "{shown:?}");
    let calls: Vec<u32> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Rust(r) if matches!(r.run, RustCall::Task(_)) => Some(r.call),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 1, "{ops:?}");
    // A call posted during one from TypeScript waits for its op.
    assert!(!app.has_posted());
    drop(ops);
    assert!(app.has_posted());
    app.run_posted();
    assert_eq!(texts(&take(&mut app)), ["changed 5"]);
    app.deliver(JsEvent::Reply {
        call: calls[0],
        result: Ok(Box::new(4.0)),
    });
    assert_eq!(texts(&take(&mut app)), ["later 4"]);
}
