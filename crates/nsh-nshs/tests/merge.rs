//! A component's spread made by a call (`<Box {...handlers()} />`): the
//! call is made once for all the props it gives, and again when a signal it
//! read changes.

use nsh_core::{EventKind, EventPayload, Op};

fn take(app: &mut nsh_nshs::App) -> Vec<Op> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops
}

#[test]
fn spread_call_made_once() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/merge.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_nshs::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let ops = take(&mut app);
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
    let texts: Vec<&str> = ops
        .iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["made 1"], "{ops:#?}");
    // The style read the signal: the spread was made again.
    assert!(
        ops.iter().any(|op| matches!(op, Op::SetStyle { .. })),
        "{ops:#?}"
    );
}
