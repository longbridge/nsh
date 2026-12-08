//! `onScroll` reports where the document is scrolled, the content's size
//! and the viewport's, once laid out and whenever one of them changes. The
//! ref reads the offset, scrolls to one, and reveals a document position
//! without moving the selection; a reveal asked for before the first layout
//! waits for it.

use nsh_base::rich_editor::view::{RichEditorApi, RichEditorEvent};

use super::*;

/// The block a reveal targets: far below the first viewport.
const TARGET: usize = 60;

#[derive(Clone, PartialEq, Props)]
struct ScrollProps {
    session: Option<EditorSession>,
    target: u32,
}

#[component]
fn ScrollHarness(props: ScrollProps) -> impl IntoElement {
    let r = component_ref::<nsh_base::rich_editor::view::RichEditor>();
    let session = props.session.clone().expect("a session");
    let at = signal(String::from("-"));
    let extent = signal(String::from("-"));
    let viewport = signal(String::from("-"));
    let reports = signal(0u32);
    let read = signal(String::from("-"));
    let selection = signal(String::from("-"));
    let target = props.target;
    let api = move |f: &dyn Fn(&RichEditorApi)| {
        if let Some(api) = r.api::<RichEditorApi>() {
            f(&api);
        }
    };
    let button = move |id: &str, f: Box<dyn Fn(&RichEditorApi)>| {
        view()
            .test_id(id)
            .w(px(20.0))
            .h(px(20.0))
            .on_press(move || api(&*f))
    };
    view()
        .child(
            view().test_id("editor").w(px(400.0)).h(px(200.0)).child(
                rich_editor()
                    .editor(session.clone())
                    .size_full()
                    .component_ref(&r)
                    .on_scroll(move |e: &RichEditorEvent| {
                        let RichEditorEvent::Scroll(offset, content, size) = e else {
                            return;
                        };
                        at.set(format!("{} {}", offset.x.0, offset.y.0));
                        extent.set(format!("{} {}", content.width.0, content.height.0));
                        viewport.set(format!("{} {}", size.width.0, size.height.0));
                        reports.update(|n| *n += 1);
                    }),
            ),
        )
        .child(button(
            "to-offset",
            Box::new(|a| a.set_scroll_offset(point(px(0.0), px(320.0)))),
        ))
        .child(button(
            "read",
            Box::new(move |a| read.set(format!("{}", a.scroll_offset().y.0))),
        ))
        .child(button(
            "reveal",
            Box::new(move |a| a.reveal_position(target, false)),
        ))
        .child(button(
            "reveal-center",
            Box::new(move |a| a.reveal_position(target, true)),
        ))
        .child(button(
            "selection",
            Box::new(move |a| {
                let s = a.selection();
                selection.set(format!("{}-{}", s.from, s.to))
            }),
        ))
        .child(text(move || format!("At {}", at.get())))
        .child(text(move || format!("Extent {}", extent.get())))
        .child(text(move || format!("Viewport {}", viewport.get())))
        .child(text(move || format!("Reports {}", reports.get())))
        .child(text(move || format!("Read {}", read.get())))
        .child(text(move || format!("Selection {}", selection.get())))
        .child(text("Ready"))
}

/// The text after `prefix`, trimmed.
fn line(app: &Headless, prefix: &str) -> String {
    app.screen()
        .texts()
        .iter()
        .find_map(|t| {
            t.trim()
                .strip_prefix(prefix)
                .map(str::trim)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| panic!("no text starting with {prefix:?}"))
}

/// The two numbers after `prefix`.
fn pair(app: &Headless, prefix: &str) -> [f32; 2] {
    line(app, prefix)
        .split(' ')
        .map(|v| v.parse().unwrap())
        .collect::<Vec<f32>>()
        .try_into()
        .unwrap_or_else(|_| panic!("{prefix:?} has two numbers"))
}

/// The document position where block `index` starts.
fn block_pos(session: &EditorSession, index: usize) -> u32 {
    let state = session.state();
    let doc = state.doc();
    let mut pos = 0usize;
    for (i, child) in doc.content().iter().enumerate() {
        if i == index {
            return pos as u32;
        }
        pos += child.node_size();
    }
    panic!("no block {index}")
}

fn start() -> (Headless, EditorSession, u32) {
    let content: Vec<Value> = (0..100)
        .map(|i| json!({"type": "paragraph", "content": [{"type": "text", "text": format!("Paragraph {i}")}]}))
        .collect();
    let session = session(json!({"type": "doc", "content": content}));
    let target = block_pos(&session, TARGET);
    let mut app = Headless::start(EngineConfig {
        viewport: Size::new(px(800.0), px(600.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<ScrollHarness>({
            let session = session.clone();
            move || ScrollProps {
                session: Some(session.clone()),
                target,
            }
        }))
    })
    .expect("the engine starts");
    app.wait_for("text:Ready").unwrap();
    (app, session, target)
}

#[test]
fn the_editor_reports_its_scroll_and_the_ref_reads_scrolls_and_reveals() {
    let (mut app, _session, _target) = start();
    // Once laid out: at the top, the viewport the editor's box, the
    // content taller than it (100 paragraphs).
    app.wait_until("the first report", Duration::from_secs(5), |s| {
        s.texts()
            .iter()
            .any(|t| t.trim().strip_prefix("Extent ").is_some_and(|v| v != "-"))
    })
    .unwrap();
    assert_eq!(pair(&app, "At "), [0.0, 0.0]);
    let extent = pair(&app, "Extent ");
    assert_eq!(extent[0], 400.0, "the content is as wide as the viewport");
    assert!(extent[1] > 1_000.0, "the content is taller: {extent:?}");
    assert_eq!(pair(&app, "Viewport "), [400.0, 200.0]);
    let first_reports: u32 = line(&app, "Reports ").parse().unwrap();

    // The user scrolls down.
    app.scroll("id:editor", px(100.0)).unwrap();
    app.wait_until("the scroll reported", Duration::from_secs(5), |s| {
        s.texts().iter().any(|t| t.trim() == "At 0 100")
    })
    .unwrap();

    // The ref scrolls to an offset and reports it; `x` is ignored.
    app.press("id:to-offset").unwrap();
    app.wait_until("the ref's offset", Duration::from_secs(5), |s| {
        s.texts().iter().any(|t| t.trim() == "At 0 320")
    })
    .unwrap();
    app.press("id:read").unwrap();
    assert_eq!(line(&app, "Read "), "320");
    assert!(
        line(&app, "Reports ").parse::<u32>().unwrap() > first_reports,
        "each move is reported"
    );

    // A reveal scrolls a position into view and leaves the selection be.
    app.press("id:selection").unwrap();
    let before = line(&app, "Selection ");
    app.press("id:reveal").unwrap();
    app.wait_until("the target block in view", Duration::from_secs(5), |s| {
        s.texts().iter().any(|t| t.trim() == "Paragraph 60")
    })
    .unwrap();
    app.press("id:selection").unwrap();
    assert_eq!(line(&app, "Selection "), before);

    // Centered, the block sits in the middle of the viewport.
    app.press("id:reveal-center").unwrap();
    app.wait_until("the target block centered", Duration::from_secs(5), |s| {
        let editor = s
            .layout_nodes()
            .into_iter()
            .find(|n| n.test_id.as_deref() == Some("editor"));
        let block = s.layout_nodes().into_iter().find(|n| {
            n.text
                .as_ref()
                .is_some_and(|t| t.text.text == "Paragraph 60")
        });
        let (Some(editor), Some(block)) = (editor, block) else {
            return false;
        };
        let middle = block.bounds.origin.y.0 + block.bounds.size.height.0 / 2.0;
        let want = editor.bounds.origin.y.0 + editor.bounds.size.height.0 / 2.0;
        (middle - want).abs() < 2.0
    })
    .unwrap();

    // Nothing moved: nothing more is reported.
    let reports: u32 = line(&app, "Reports ").parse().unwrap();
    app.press("id:reveal").unwrap();
    app.wait(Duration::from_millis(100)).unwrap();
    assert_eq!(line(&app, "Reports ").parse::<u32>().unwrap(), reports);
}

#[derive(Clone, PartialEq, Props)]
struct EarlyProps {
    session: Option<EditorSession>,
    target: u32,
}

#[component]
fn EarlyReveal(props: EarlyProps) -> impl IntoElement {
    let r = component_ref::<nsh_base::rich_editor::view::RichEditor>();
    let session = props.session.clone().expect("a session");
    let target = props.target;
    let at = signal(String::from("-"));
    // As a TSX effect on the ref: the editor is rendered, not laid out.
    nsh_core::element::after_render(move || {
        if let Some(api) = r.api::<RichEditorApi>() {
            api.reveal_position(target, true);
        }
    });
    view()
        .w(px(400.0))
        .h(px(200.0))
        .child(
            rich_editor()
                .editor(session.clone())
                .size_full()
                .test_id("editor")
                .component_ref(&r)
                .on_scroll(move |e: &RichEditorEvent| {
                    if let RichEditorEvent::Scroll(offset, _, _) = e {
                        at.set(format!("At {}", offset.y.0));
                    }
                }),
        )
        .child(text(move || at.get()))
}

#[test]
fn a_reveal_asked_before_the_first_layout_applies_once_laid_out() {
    let content: Vec<Value> = (0..100)
        .map(|i| json!({"type": "paragraph", "content": [{"type": "text", "text": format!("Paragraph {i}")}]}))
        .collect();
    let session = session(json!({"type": "doc", "content": content}));
    let target = block_pos(&session, TARGET);
    let mut app = Headless::start(EngineConfig {
        viewport: Size::new(px(400.0), px(300.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<EarlyReveal>(move || {
            EarlyProps {
                session: Some(session.clone()),
                target,
            }
        }))
    })
    .expect("the engine starts");
    // The reveal ran before the viewport or the blocks were laid out: it
    // scrolls once they are.
    app.wait_until("the early reveal scrolled", Duration::from_secs(5), |s| {
        s.texts().iter().any(|t| {
            t.trim()
                .strip_prefix("At ")
                .is_some_and(|v| v != "-" && v.parse::<f32>().is_ok_and(|y| y > 0.0))
        })
    })
    .unwrap();
    // Centered: the target block sits in the middle of the editor.
    let editor = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| n.test_id.as_deref() == Some("editor"))
        .expect("the editor's box");
    let block = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find(|n| {
            n.text
                .as_ref()
                .is_some_and(|t| t.text.text == "Paragraph 60")
        })
        .expect("the target block");
    let middle = block.bounds.origin.y.0 + block.bounds.size.height.0 / 2.0;
    let want = editor.bounds.origin.y.0 + editor.bounds.size.height.0 / 2.0;
    assert!(
        (middle - want).abs() < 2.0,
        "the block is centered: {middle} vs {want}"
    );
}
