//! `computed(async fn)`, `resource`, `linkedSignal` and `<Loading>`
//! (`runtime/resource.ts`): loads, their states, the boundary's fallback.

use nsh_core::Op;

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
fn loads_states_and_the_boundary() {
    let path =
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/resource.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_tsl::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    // (The panel is made under the boundary, which shows its fallback.)
    let start = texts(&mut app);
    assert!(
        start.contains(&"pending true [] none 1/0 5 EARTH".to_owned()),
        "{start:?}"
    );
    assert!(start.contains(&"waiting".to_owned()), "{start:?}");
    let frame = |app: &mut nsh_tsl::App| {
        assert!(app.wants_frame());
        app.run_frame(std::time::Duration::from_millis(1));
        texts(app)
    };
    assert_eq!(
        frame(&mut app).last().map(String::as_str),
        Some("ready false [Moon@Earth] Moon@Earth 1/0 5 EARTH")
    );
    assert_eq!(
        frame(&mut app).last().map(String::as_str),
        Some("refreshing true [Moon@Earth] Moon@Earth 2/1 4 MARS")
    );
    assert_eq!(
        frame(&mut app).last().map(String::as_str),
        Some("ready false [Phobos@Mars,Deimos@Mars] Phobos@Mars 2/1 4 MARS")
    );
}
