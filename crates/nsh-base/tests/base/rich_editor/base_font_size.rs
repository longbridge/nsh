//! The lengths that go with the text are in `rem`: they follow the theme's
//! base font size (the token `font-size`), as the text does.

use nsh_base::rich_editor::{
    extensions::{ExtensionManager, kit},
    view::RichEditorClasses,
};
use nsh_testing::LayoutNode;

use super::*;

/// A bullet list, a done task and a table of one cell.
fn lists_and_table() -> EditorSession {
    let manager = ExtensionManager::with_core(vec![kit::starter_kit(), kit::table_kit()]).unwrap();
    let schema = manager.schema().clone();
    let paragraph =
        |text: &str| json!({"type": "paragraph", "content": [{"type": "text", "text": text}]});
    let doc = schema
        .node_from_json(&json!({"type": "doc", "content": [
            {"type": "bulletList", "content": [
                {"type": "listItem", "content": [paragraph("one")]},
            ]},
            {"type": "taskList", "content": [
                {"type": "taskItem", "attrs": {"checked": true}, "content": [paragraph("done")]},
            ]},
            {"type": "table", "content": [{"type": "tableRow", "content": [
                {"type": "tableCell", "content": [paragraph("cell")]},
            ]}]},
        ]}))
        .unwrap();
    let state = EditorState::create(
        EditorStateConfig::new(schema)
            .doc(doc)
            .plugins(manager.plugins()),
    )
    .unwrap();
    EditorSession::new(state, NodeViews::new())
}

#[component]
fn Marked(props: HarnessProps) -> impl IntoElement {
    let mut classes = RichEditorClasses::default();
    classes.task_checkbox = Some("size-6".into());
    classes.task_checkmark = Some("text-primary".into());
    view().w(px(600.0)).h(px(400.0)).child(
        rich_editor()
            .editor(props.session.clone().expect("a session"))
            .classes(classes)
            .size_full(),
    )
}

#[test]
fn markers_checkmarks_and_cells_follow_the_base_font_size() {
    for scale in [1.0, 1.25, 0.875] {
        let theme = format!(
            r#"{{ "cssVars": {{ "theme": {{ "font-size": "{}px" }} }} }}"#,
            16.0 * scale
        );
        let root = nsh_testing::windowed_root_with::<Marked>(|| HarnessProps {
            session: Some(lists_and_table()),
        })
        .tokens(nsh_base::tokens_of(Some(&theme)).unwrap());
        let mut config = EngineConfig {
            viewport: Size::new(px(800.0), px(900.0)),
            ..EngineConfig::new(root)
        };
        config.environment.os = Os::Linux;
        config.environment.idiom = Idiom::Desktop;
        let mut app = Headless::start(config).expect("the engine starts");
        see(&mut app, "cell");
        see(&mut app, "\u{2713}");
        let nodes = app.screen().layout_nodes();
        let reads = |text: &str| -> &LayoutNode {
            nodes
                .iter()
                .find(|n| n.text.as_ref().is_some_and(|t| t.text.text == text))
                .unwrap_or_else(|| panic!("no text reads {text:?}"))
        };
        // Layout puts frames on whole points.
        let is = |what: &str, points: Points, at_16: f32| {
            assert!(
                (points.0 - at_16 * scale).abs() <= 0.5,
                "{what} at {scale}: {points:?}"
            );
        };
        let marker = reads("•");
        is("a marker's box", marker.bounds.size.width, 32.0);
        let content = marker.text.as_ref().unwrap().content;
        is("a marker's room", content.size.width, 26.0);
        is(
            "a check mark's line",
            reads("\u{2713}").bounds.size.height,
            14.0,
        );
        // A cell's padding: from the first box around its text that starts
        // before it.
        let text = reads("cell");
        let mut around = text;
        while around.bounds.origin.x == text.bounds.origin.x {
            around = nodes
                .iter()
                .find(|n| n.id == around.parent)
                .expect("the cell");
        }
        let padding = text.bounds.origin - around.bounds.origin;
        is("a cell's padding", padding.x, 8.0);
        is("a cell's padding above", padding.y, 4.0);
    }
}
