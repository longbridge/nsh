//! UI sets' module functions on ts-lite: arguments and results as JSON,
//! ops and tasks queued for the core, their answers delivered back.

use nsh_core::{
    Op,
    element::{JsEvent, RustCall},
    platform::Environment,
};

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
fn sync_calls_ops_and_answers() {
    let _ = env_logger::builder().is_test(true).try_init();
    let path =
        format!("{}/tests/fixtures/modules.tsx", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_tsl::App::start_with(
        &path,
        &source,
        &[nsh_base::registry()],
        &Environment::default(),
    ) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let ops = take(&mut app);
    let shown = texts(&ops);
    assert!(
        shown.contains(&"blocks 2 Title\n\nSome text.".to_owned()),
        "{shown:?}"
    );
    let calls: Vec<u32> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Rust(r) if matches!(r.run, RustCall::Task(_) | RustCall::Op(_)) => Some(r.call),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 2, "{ops:?}");
    app.deliver(JsEvent::Reply {
        call: calls[0],
        result: Ok(Box::new(
            serde_json::json!({ "action": "ok", "value": null }),
        )),
    });
    assert_eq!(texts(&take(&mut app)), ["action ok"]);
    app.deliver(JsEvent::Reply {
        call: calls[1],
        result: Err(nsh_core::element::Thrown::Type("no actions".into())),
    });
    assert_eq!(texts(&take(&mut app)), ["TypeError"]);
}
