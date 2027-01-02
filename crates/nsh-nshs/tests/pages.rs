//! Pages taken out one after another: their views go in the next idle
//! moments, not with a collection seconds later.

use nsh_core::{EventKind, EventPayload};

mod common;
use common::Tree;

#[test]
fn a_page_taken_out_is_freed_while_idle() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/pages.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_nshs::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let mut tree = Tree::default();
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops.drain(..).for_each(|op| tree.apply(op));
    app.collect_garbage();
    let button = tree.pressable[0];
    let mut most = 0;
    for _ in 0..20 {
        app.dispatch_event(button, EventKind::Press, &EventPayload::None);
        app.take_ops(&mut ops);
        ops.drain(..).for_each(|op| tree.apply(op));
        while app.work_while_idle() {}
        app.take_ops(&mut ops);
        ops.drain(..).for_each(|op| tree.apply(op));
        most = most.max(tree.alive.len());
    }
    let shown = tree.count(1);
    assert!(shown > 1200, "{shown} shown");
    // (At most the page before is left beside the one shown.)
    assert!(most <= 2 * shown + 12, "{most} alive, {shown} shown");
}
