//! `computed(async fn)`, `resource`, `linkedSignal` and `<Loading>`
//! (`runtime/resource.ts`): loads, their states, the boundary's fallback.

mod common;

use nsh_core::Op;

fn texts(app: &mut nsh_nshs::App) -> Vec<String> {
    common::take(app)
        .into_iter()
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
    let mut app = match nsh_nshs::App::start(&path, &source) {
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
    let frame = |app: &mut nsh_nshs::App| {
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
        Some("refreshing true [Moon@Earth] Moon@Earth 2/0 4 MARS")
    );
    assert_eq!(
        frame(&mut app).last().map(String::as_str),
        Some("ready false [Phobos@Mars,Deimos@Mars] Phobos@Mars 2/0 4 MARS")
    );
}

#[test]
fn an_unset_source_clears_the_last_error() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/resource_source.tsx"
    )
    .replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = nsh_nshs::App::start(&path, &source).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        texts(&mut app).last().map(String::as_str),
        Some("errored none failed")
    );
    for shown in [
        "unresolved none fine",
        "ready user 2 fine",
        "errored user 2 failed",
        "ready user 2 fine",
    ] {
        assert!(app.wants_frame());
        app.run_frame(std::time::Duration::from_millis(1));
        assert_eq!(texts(&mut app).last().map(String::as_str), Some(shown));
    }
}
