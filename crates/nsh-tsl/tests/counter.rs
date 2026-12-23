//! The counter example on ts-lite: the ops of its first render, then a tap
//! on `+1`.

use nsh_core::{EventKind, EventPayload, Op};

#[test]
fn counter_renders_and_counts() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/counter/App.tsx"
    )
    .replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_tsl::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    let texts: Vec<String> = ops
        .iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t == "0"), "{texts:?}");
    let buttons: Vec<u32> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Listen {
                id,
                event: EventKind::Press,
                enabled: true,
            } => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(buttons.len(), 2, "{ops:#?}");
    app.dispatch_event(buttons[1], EventKind::Press, &EventPayload::None);
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    let texts: Vec<String> = ops
        .iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|t| t == "1"), "{ops:#?}");
    assert!(texts.iter().any(|t| t == "• " || t == "1"), "{ops:#?}");
}
