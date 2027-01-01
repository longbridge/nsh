//! The rows of `<Each>` (`runtime/rt.ts`): moved with as few ops as it
//! takes, in the right order whatever changed, and freed once collected.

use nsh_core::{EventKind, EventPayload, Op};

mod common;
use common::Tree;

#[test]
fn moved_and_freed() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rows.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_nshs::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let mut tree = Tree::default();
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops.drain(..).for_each(|op| tree.apply(op));
    let button = tree.pressable[0];
    for step in 1..=300 {
        app.dispatch_event(button, EventKind::Press, &EventPayload::None);
        app.take_ops(&mut ops);
        let moves = ops
            .iter()
            .filter(|op| matches!(op, Op::Insert { .. } | Op::Remove { .. }))
            .count();
        match step {
            1 => assert_eq!(moves, 2, "a swap: {ops:?}"),
            2 => assert_eq!(moves, 1, "the last first: {ops:?}"),
            4 => assert_eq!(moves, 9, "all removed: {ops:?}"),
            _ => {}
        }
        ops.drain(..).for_each(|op| tree.apply(op));
        let mut words = Vec::new();
        tree.words(1, &mut words);
        let from = words.iter().position(|w| w == "before").unwrap();
        let said = words[..from].concat();
        let rows = &words[from + 1..words.len() - 1];
        assert_eq!(rows.join(" "), said, "step {step}");
        assert_eq!(words.last().unwrap(), "after");
        if step % 10 == 0 {
            app.collect_garbage();
        }
    }
    app.collect_garbage();
    app.take_ops(&mut ops);
    assert!(ops.iter().any(|op| matches!(op, Op::Release { .. })));
    ops.drain(..).for_each(|op| tree.apply(op));
    // (What the last change let go may still be held until the next.)
    let (alive, shown) = (tree.alive.len(), tree.count(1));
    assert!(alive <= shown + 12, "{alive} alive, {shown} shown");
}
