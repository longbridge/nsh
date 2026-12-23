//! A document of more blocks than an editor mounts: the ones near the
//! viewport stand between two spacers, worked out from the blocks laid out.

use nsh_base::{rich_editor::state::Selection, text_view::PartStyle};
use nsh_core::{LineHeight, PropertyValue, StyleKey, element::Style};

use super::*;

#[derive(Clone, PartialEq, Props)]
struct LongDocumentProps {
    session: Option<EditorSession>,
    line_height: f32,
}

#[component]
fn LongDocument(props: LongDocumentProps) -> impl IntoElement {
    let session = props.session.clone().expect("a session");
    let lines = LineHeight::Points(px(props.line_height));
    let mut styles = nsh_base::rich_editor::view::RichEditorStyles::default();
    styles.content = Some(PartStyle(
        Style::default().with(StyleKey::LineHeight, PropertyValue::LineHeight(lines)),
    ));
    view()
        .size_full()
        .child(
            view()
                .test_id("editor")
                .flex_1()
                .min_h(px(0.0))
                .child(rich_editor().editor(session).styles(styles).size_full()),
        )
        .child(text("Ready"))
}

/// Opens 400 paragraphs of `text` the way apps run, at `pixel_ratio`: the
/// scroll view culls its content, which test drivers do not do otherwise.
/// A line of text is `line_height` high.
fn start(text: impl Fn(usize) -> String, pixel_ratio: f32, line_height: f32) -> Headless {
    let captured = Arc::new(std::sync::Mutex::new(None));
    let capture = captured.clone();
    let mut config = EngineConfig {
        viewport: Size::new(px(600.0), px(300.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<LongDocument>(move || {
            let session = session(paragraphs(&["first"]));
            *capture.lock().unwrap() = Some(session.clone());
            LongDocumentProps {
                session: Some(session),
                line_height,
            }
        }))
    };
    config.environment.os = Os::Linux;
    config.environment.apple_keyboard = false;
    config.environment.idiom = Idiom::Desktop;
    config.environment.pixel_ratio = pixel_ratio;
    let mut app = Headless::start(config).expect("the engine starts");
    app.wait_for("text:Ready").unwrap();
    app.engine().control().set_content_culling(true);

    let session = captured.lock().unwrap().clone().expect("session mounted");
    let texts: Vec<String> = (0..400).map(text).collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let state = session.state();
    let doc = state.schema().node_from_json(&paragraphs(&texts)).unwrap();
    let mut tr = state.tr();
    tr.replace_with(0, state.doc().content().size(), doc.content().clone())
        .unwrap();
    let start = Selection::at_start(tr.doc());
    tr.set_selection(start);
    session.dispatch(tr).unwrap();
    app.type_text("id:editor", "").unwrap();
    app
}

/// The rows in view, and where each one's top is.
fn rows(app: &Headless) -> Vec<(String, f32)> {
    let nodes = app.screen().layout_nodes();
    let editor = nodes
        .iter()
        .find(|n| n.test_id.as_deref() == Some("editor"))
        .expect("the editor")
        .bounds;
    nodes
        .iter()
        .filter(|n| n.bounds.top() >= editor.top() && n.bounds.bottom() <= editor.bottom())
        .filter_map(|n| Some((n.text.as_ref()?.text.text.to_string(), n.bounds.top().0)))
        .filter(|(text, _)| text.starts_with("row"))
        .collect()
}

/// The spacers move the blocks to places where their heights round to other
/// device pixels, and are worked out from those heights: that comes to rest.
#[test]
fn a_long_document_comes_to_rest_after_a_scroll() {
    let words = "Some words that fill the line and go on to the next one. ";
    // A line is no whole number of device pixels high.
    for (pixel_ratio, line_height, repeat) in [(1.5, 20.4, 2), (1.25, 17.3, 6)] {
        let text = |i| format!("row{i:03} {}", words.repeat(repeat));
        let mut app = start(text, pixel_ratio, line_height);
        app.scroll("id:editor", px(1.0e6)).unwrap();
        app.wait(Duration::from_millis(500)).unwrap();
        let before = app.work_counts().unwrap();
        app.wait(Duration::from_millis(500)).unwrap();
        let layouts = app.work_counts().unwrap().since(before).layouts;
        assert_eq!(
            layouts, 0,
            "still laid out half a second after the scroll, at {pixel_ratio}x"
        );
    }
}

/// Text moves by what is scrolled, while the blocks that leave the window
/// give way to a spacer.
#[test]
fn scrolling_a_long_document_does_not_shift_its_text() {
    let mut app = start(|i| format!("row{i:03}"), 1.25, 18.62);
    for step in 0..50 {
        let before = rows(&app);
        app.scroll("id:editor", px(100.0)).unwrap();
        app.wait(Duration::from_millis(60)).unwrap();
        let after = rows(&app);
        let shift = before
            .iter()
            .find_map(|(text, was)| {
                let (_, now) = after.iter().find(|(t, _)| t == text)?;
                Some(now + 100.0 - was)
            })
            .expect("a row stays in view");
        // A device pixel, 0.8 points, is rounding.
        assert!(shift.abs() < 1.0, "step {step} shifted the text by {shift}");
    }
}
