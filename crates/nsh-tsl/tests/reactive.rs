//! The reactive graph (`runtime/reactive.ts`): the order computations run
//! in, the links between them and what they read, and disposal.

use nsh_core::Op;

#[test]
fn order_links_and_disposal() {
    let path =
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/reactive.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_tsl::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    let texts: Vec<String> = ops
        .into_iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        [
            "owner first: ran 90, 0 wrong",
            "memos: 1 3 2 3",
            "batch: render 5, user 5",
            "error: no, ran 2",
            "dispose: 10 then 0, cleaned 20",
            "random: 0 wrong, links ok",
            "many: 4558500",
        ]
    );
}
