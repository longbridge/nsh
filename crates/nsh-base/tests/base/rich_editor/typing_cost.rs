//! What a key costs follows the edit and the blocks in view, not the
//! length of the document (#3950).

use std::time::{Duration, Instant};

use super::*;

#[derive(Clone, PartialEq, Props)]
struct LeanProps {
    session: Option<EditorSession>,
}

/// An editor alone: no readout of the whole document on each change.
#[component]
fn Lean(props: LeanProps) -> impl IntoElement {
    let session = props.session.clone().expect("a session");
    view()
        .child(
            view()
                .test_id("editor")
                .w(px(600.0))
                .h(px(400.0))
                .child(rich_editor().editor(session).size_full()),
        )
        .child(text("Ready"))
}

/// A document of `n` top-level blocks: headings, paragraphs, lists,
/// quotes and code.
fn long_doc(n: usize) -> Value {
    let t = |s: String| json!([{"type": "text", "text": s}]);
    let content: Vec<Value> = (0..n)
        .map(|i| match i % 5 {
            0 => json!({"type": "heading", "attrs": {"level": 2}, "content": t(format!("Heading {i}"))}),
            1 => json!({"type": "bulletList", "content": [
                {"type": "listItem", "content": [{"type": "paragraph", "content": t(format!("item {i}"))}]},
                {"type": "listItem", "content": [{"type": "paragraph", "content": t(format!("more {i}"))}]},
            ]}),
            2 => json!({"type": "blockquote", "content": [{"type": "paragraph", "content": t(format!("quote {i}"))}]}),
            3 => json!({"type": "codeBlock", "content": t(format!("let x = {i};\nlet y = x;"))}),
            _ => json!({"type": "paragraph", "content": t(format!("Paragraph {i} with some words in it."))}),
        })
        .collect();
    json!({"type": "doc", "content": content})
}

/// The median and p95 of 20 keys typed at the start of a document of
/// `n` blocks.
fn key_times(n: usize) -> (Duration, Duration) {
    let doc = long_doc(n);
    let mut config = EngineConfig {
        viewport: Size::new(px(800.0), px(900.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<Lean>(move || LeanProps {
            session: Some(session(doc.clone())),
        }))
    };
    config.environment.os = Os::Linux;
    let mut app = Headless::start(config).expect("the engine starts");
    app.wait_for("text:Ready").unwrap();
    app.type_text("id:editor", "w").unwrap();
    let mut times: Vec<Duration> = (0..20)
        .map(|_| {
            let at = Instant::now();
            app.type_text("id:editor", "x").unwrap();
            at.elapsed()
        })
        .collect();
    times.sort();
    (times[10], times[18])
}

/// Run with `--ignored --nocapture` in release for the numbers.
#[test]
#[ignore = "timing, for #3950"]
fn key_cost_by_document_length() {
    for n in [1_000, 5_000, 26_000] {
        let (p50, p95) = key_times(n);
        eprintln!("blocks {n:>6}: key p50 {p50:?} p95 {p95:?}");
    }
}
