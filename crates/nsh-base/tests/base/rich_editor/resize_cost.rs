//! What a width change costs while the whole document is selected
//! (#4353): the blocks in view wrap again, and their selection boxes
//! follow without making their views again.

use std::time::{Duration, Instant};

use super::*;

#[derive(Clone, PartialEq, Props)]
struct FillProps {
    session: Option<EditorSession>,
}

/// An editor filling the window.
#[component]
fn Fill(props: FillProps) -> impl IntoElement {
    let session = props.session.clone().expect("a session");
    view()
        .size_full()
        .child(
            view()
                .test_id("editor")
                .flex_1()
                .child(rich_editor().editor(session).size_full()),
        )
        .child(text("Ready"))
}

/// A document of `n` top-level blocks of wrapping text: headings,
/// paragraphs, lists, quotes and code.
fn long_doc(n: usize) -> Value {
    let words = "Some words in a sentence that wraps over a few lines as the window narrows, ";
    let t = |s: String| json!([{"type": "text", "text": s}]);
    let content: Vec<Value> = (0..n)
        .map(|i| match i % 5 {
            0 => json!({"type": "heading", "attrs": {"level": 2}, "content": t(format!("Heading {i} {words}"))}),
            1 => json!({"type": "bulletList", "content": [
                {"type": "listItem", "content": [{"type": "paragraph", "content": t(format!("item {i} {words}"))}]},
                {"type": "listItem", "content": [{"type": "paragraph", "content": t(format!("more {i} {words}"))}]},
            ]}),
            2 => json!({"type": "blockquote", "content": [{"type": "paragraph", "content": t(format!("quote {i} {words}{words}"))}]}),
            3 => json!({"type": "codeBlock", "content": t(format!("let x = {i};\nlet y = x;"))}),
            _ => json!({"type": "paragraph", "content": t(format!("Paragraph {i} {words}{words}{words}"))}),
        })
        .collect();
    json!({"type": "doc", "content": content})
}

/// The median and p95 of 60 width changes of an editor over a document
/// of `n` blocks, all selected when `select_all`.
fn resize_times(n: usize, select_all: bool) -> (Duration, Duration) {
    let doc = long_doc(n);
    let mut config = EngineConfig {
        viewport: Size::new(px(800.0), px(900.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<Fill>(move || FillProps {
            session: Some(session(doc.clone())),
        }))
    };
    config.environment.os = Os::Linux;
    let mut app = Headless::start(config).expect("the engine starts");
    app.wait_for("text:Ready").unwrap();
    app.type_text("id:editor", "w").unwrap();
    if select_all {
        app.press_key("ctrl+a").unwrap();
    }
    app.settle();
    let mut times: Vec<Duration> = (1..=60)
        .map(|i| {
            let size = Size::new(px(800.0 + 13.0 * i as f32), px(900.0 + 7.0 * i as f32));
            let at = Instant::now();
            app.set_viewport(size).unwrap();
            app.settle();
            at.elapsed()
        })
        .collect();
    times.sort();
    (times[30], times[57])
}

/// Run with `--ignored --nocapture` in release for the numbers.
#[test]
#[ignore = "timing, for #4353"]
fn resize_cost_with_the_document_selected() {
    let only = std::env::var("RESIZE_COST_SELECTED").ok().map(|v| v == "1");
    for n in [2_000] {
        for select_all in [false, true] {
            if only.is_some_and(|only| only != select_all) {
                continue;
            }
            let (p50, p95) = resize_times(n, select_all);
            eprintln!("blocks {n:>5} selected {select_all:>5}: resize p50 {p50:?} p95 {p95:?}");
        }
    }
}
