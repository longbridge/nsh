//! `requestAnimationFrame` on ts-lite (`nsh:globals`): callbacks wait for
//! a display frame, get its time, and may request the next one.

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
fn animation_frames() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/frames.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_tsl::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    assert_eq!(texts(&mut app), ["frames 0 false"]);
    for n in 1..=3 {
        assert!(app.wants_frame(), "before frame {n}");
        app.run_frame(std::time::Duration::from_millis(2));
        assert_eq!(texts(&mut app), [format!("frames {n} true")]);
    }
    // (The third callback asks for no more; the cancelled one never ran.)
    assert!(!app.wants_frame());
}
