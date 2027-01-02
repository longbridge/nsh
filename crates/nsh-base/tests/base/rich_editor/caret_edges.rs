//! The caret, the drop cursor and the gap cursor at the edges of a content
//! box without padding, which the editor clips its text to: they are as wide
//! (or as high) there as anywhere else.

use nsh_testing::DragOptions;

use super::*;

const CARET: &str = "id:rich-editor-caret";
const DROP_CURSOR: &str = "id:rich-editor-drop-cursor";

/// The bounds of the view `selector` names, which nothing around it cuts.
fn whole(app: &Headless, selector: &str) -> Bounds<Points> {
    let layout = app.screen().layout(selector).unwrap();
    let layout = layout.unwrap_or_else(|| panic!("no {selector}"));
    assert!(!layout.clipped, "{selector} is cut: {:?}", layout.bounds);
    layout.bounds
}

fn focus_start(app: &mut Headless) {
    app.type_text("id:editor", "").unwrap();
    keys(app, &["ctrl+home"]);
    see(app, "Sel 1-1");
}

/// The same to a hundredth of a point: a third of a pixel has no exact value.
fn same(a: Points, b: Points) -> bool {
    (a - b).0.abs() < 0.01
}

/// An editor of 600 points whose every letter is 20 wide, at `pixel_ratio`.
fn start_measured(
    make: impl Fn() -> EditorSession + Send + Sync + 'static,
    pixel_ratio: f32,
) -> Headless {
    let mut config = EngineConfig {
        viewport: Size::new(px(800.0), px(900.0)),
        clock: nsh_engine::Clock::manual(std::time::SystemTime::now()),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<Harness>(move || {
            HarnessProps {
                session: Some(make()),
            }
        }))
    };
    config.environment.os = Os::Linux;
    config.environment.apple_keyboard = false;
    config.environment.idiom = Idiom::Desktop;
    config.environment.pixel_ratio = pixel_ratio;
    let mut app =
        Headless::start_with_text_engine(config, || super::sizing::ProportionalWrapEngine)
            .expect("the engine starts");
    app.wait_for("text:Ready").unwrap();
    app
}

#[test]
fn the_caret_is_whole_at_both_ends_of_a_line() {
    for ratio in [1.0, 2.0, 2.625, 3.0] {
        // 30 letters of 20 points: the line is as wide as the editor.
        let mut app = start_measured(|| session(paragraphs(&[&"a".repeat(30)])), ratio);
        let editor = whole(&app, "id:editor");
        focus_start(&mut app);
        let start = whole(&app, CARET);
        assert!(same(start.left(), editor.left()), "{ratio}: {start:?}");

        keys(&mut app, &["right"]);
        see(&mut app, "Sel 2-2");
        // Between two letters it is centred, to the nearest pixel.
        let between = whole(&app, CARET);
        let off = between.center().x - (editor.left() + px(20.0));
        assert!(off.0.abs() <= 1.0 / ratio, "{ratio}: {between:?}");
        assert!(same(between.size.width, start.size.width), "{ratio}");

        keys(&mut app, &["end"]);
        see(&mut app, "Sel 31-31");
        let end = whole(&app, CARET);
        assert!(same(end.right(), editor.right()), "{ratio}: {end:?}");
        assert!(same(end.size.width, start.size.width), "{ratio}");
    }
}

#[test]
fn the_drop_cursor_is_whole_at_both_ends_of_a_line() {
    let (first, second) = ("a".repeat(30), "b".repeat(30));
    for at_end in [false, true] {
        let doc = paragraphs(&[&first, &second]);
        let mut app = start_measured(move || session(doc.clone()), 2.0);
        focus_start(&mut app);
        keys(&mut app, &["down", "shift+end"]);
        see(&mut app, "Sel 33-63");
        let from = whole(&app, &format!("text:{second}"));
        let to = whole(&app, &format!("text:{first}"));
        let x = match at_end {
            true => to.right() - px(1.0),
            false => to.left() + px(1.0),
        };
        app.drag_and_hold(
            &format!("text:{second}"),
            Point::new(x, to.center().y) - from.center(),
            DragOptions::default(),
        )
        .unwrap();
        let cursor = whole(&app, DROP_CURSOR);
        assert!(same(cursor.size.width, px(1.5)), "{cursor:?}");
        app.drop_held().unwrap();
    }
}

#[test]
fn lines_between_blocks_are_whole_above_the_first_and_below_the_last() {
    // 19 atoms of 20 points and the trailing paragraph: as high as the editor.
    let stocks: Vec<Value> = (0..19)
        .map(|i| json!({"type": "stock", "attrs": {"symbol": i.to_string()}}))
        .collect();
    let session = session(json!({"type": "doc", "content": stocks}));
    let held = session.clone();
    let mut app = start_measured(move || session.clone(), 2.0);
    let editor = whole(&app, "id:editor");

    // The gap cursor above the first atom, known by its size.
    app.type_text("id:editor", "").unwrap();
    keys(&mut app, &["ctrl+home", "left"]);
    see(&mut app, "Sel 0-0");
    let gap = Size::new(px(20.0), px(1.5));
    let nodes = app.screen().layout_nodes();
    let gap = nodes.iter().find(|n| n.bounds.size == gap).unwrap().bounds;
    assert!(same(gap.top(), editor.top()), "{gap:?}");

    // The line a block carried by its handle shows.
    app.press("text:Stock 9").unwrap();
    see(&mut app, "Sel 9-10");
    let x = editor.center().x;
    held.drag_block(9, Point::new(x, editor.top() + px(1.0)));
    app.settle();
    let first = whole(&app, DROP_CURSOR);
    assert!(same(first.top(), editor.top()), "{first:?}");
    held.drag_to(Point::new(x, editor.bottom() - px(1.0)));
    app.settle();
    let last = whole(&app, DROP_CURSOR);
    assert!(same(last.bottom(), editor.bottom()), "{last:?}");
    assert!(same(last.size.height, px(1.5)), "{last:?}");
    held.end_drag();
}

/// A desktop tells the editor where text dragged from another app is.
#[test]
fn text_dragged_over_the_editor_shows_where_it_would_go() {
    use nsh_core::{EventKind, EventPayload, MouseEvent};
    let mut app = start_measured(|| session(paragraphs(&["abcdef", "second"])), 2.0);
    let line = whole(&app, "text:second");
    // Heard by the one view of the editor that listens, whichever it is.
    let tell = |app: &mut Headless, kind: EventKind, payload: EventPayload| {
        for id in 1..200 {
            app.engine()
                .control()
                .dispatch_event(id, kind, payload.clone());
        }
        app.settle();
    };
    let at = Point::new(line.left() + px(1.0), line.center().y);
    let over = EventPayload::Mouse(MouseEvent::new(at, at, Default::default(), None));
    tell(&mut app, EventKind::FileDragOver, over.clone());
    let cursor = whole(&app, DROP_CURSOR);
    assert!(cursor.center().y > line.top() && cursor.center().y < line.bottom());
    assert!(same(cursor.left(), line.left()), "{cursor:?} {line:?}");
    tell(&mut app, EventKind::FileDragLeave, EventPayload::None);
    assert!(app.screen().layout(DROP_CURSOR).unwrap().is_none());

    tell(&mut app, EventKind::FileDragOver, over);
    app.drop_text("id:editor", "X", "").unwrap();
    assert!(app.screen().layout(DROP_CURSOR).unwrap().is_none());
}
