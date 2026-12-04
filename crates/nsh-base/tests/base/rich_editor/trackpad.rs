//! The keyboard's trackpad on iOS (the space bar held, two fingers on an
//! iPad's keyboard): the caret moves as the finger does, across the line
//! and from line to line, as in a text view, rather than through the text
//! the sink holds; it is drawn steady meanwhile, and the sink holds the
//! text before the caret once the trackpad lets go.

use super::*;

/// Focuses the editor without typing.
fn focus(app: &mut Headless) {
    app.type_text("id:editor", "").unwrap();
}

/// What the editor's sink holds.
fn sink(app: &Headless) -> Option<String> {
    app.screen()
        .input_field_text("id:editor")
        .unwrap()
        .map(str::to_owned)
}

/// The keyboard's trackpad on the sink as iOS reports it: `phase`, with
/// its point in the sink but at the end. Sent to every node, as
/// [`compose`] is.
fn trackpad(app: &mut Headless, phase: &str, at: Option<Point<Points>>) {
    let mut fields = vec![("phase", PayloadValue::Str(phase.to_owned()))];
    if let Some(at) = at {
        fields.push(("position", PayloadValue::Point(at)));
    }
    for id in 1..4096 {
        app.engine().control().dispatch_event(
            id,
            EventKind::FloatingCursor,
            EventPayload::Map(fields.clone()),
        );
    }
    app.wait(Duration::from_millis(50)).unwrap();
}

/// The box of the text of the paragraph showing `line`, in the root.
fn text_box(app: &Headless, line: &str) -> Bounds<Points> {
    app.screen()
        .layout_nodes()
        .into_iter()
        .find_map(|node| node.text.filter(|text| text.text.text == line))
        .unwrap()
        .content
}

/// How wide each character of the paragraph showing `line` is.
fn advance(app: &Headless, line: &str) -> f32 {
    let paragraph = app
        .screen()
        .layout_nodes()
        .into_iter()
        .find_map(|node| node.text.filter(|text| text.text.text == line))
        .unwrap();
    char_advance(&paragraph.text)
}

/// The editor's scroll view, in the root: as wide as the content box the
/// caret moves in.
fn viewport(app: &Headless) -> Bounds<Points> {
    use nsh_core::ViewKind;

    app.screen()
        .layout_nodes()
        .into_iter()
        .find(|node| node.kind == ViewKind::Scroll)
        .expect("the editor's scroll view")
        .bounds
}

/// `at` moved `x` points right and `y` down.
fn moved(at: Point<Points>, x: f32, y: f32) -> Point<Points> {
    point(at.x + px(x), at.y + px(y))
}

/// Where the trackpad starts: UIKit's point in the sink, which says
/// nothing of where the caret is; only its moves count.
const START: Point<Points> = point(px(40.0), px(30.0));

/// The caret follows the finger along the line, past the text the sink
/// holds ("he") and back past where it started.
#[test]
fn on_ios_the_trackpad_moves_the_caret_right_and_left() {
    let mut app = start_on(paragraphs(&["hello world"]), Os::Ios, true);
    focus(&mut app);
    keys(&mut app, &["right"; 2]);
    see(&mut app, "Sel 3-3");
    let advance = advance(&app, "hello world");
    trackpad(&mut app, "start", Some(START));
    trackpad(&mut app, "move", Some(moved(START, advance * 3.25, 0.0)));
    see(&mut app, "Sel 6-6");
    trackpad(&mut app, "move", Some(moved(START, advance * 6.25, 0.0)));
    see(&mut app, "Sel 9-9");
    trackpad(&mut app, "move", Some(moved(START, -advance * 1.25, 0.0)));
    see(&mut app, "Sel 2-2");
    trackpad(&mut app, "end", None);
    see(&mut app, "Sel 2-2");
}

/// The caret goes to the next line and back to the one before, at the x
/// it moved from, each in a gesture of its own.
#[test]
fn on_ios_the_trackpad_moves_the_caret_to_the_next_and_previous_line() {
    let mut app = start_on(paragraphs(&["hello", "world"]), Os::Ios, true);
    focus(&mut app);
    keys(&mut app, &["right"; 2]);
    see(&mut app, "Sel 3-3");
    let line = (text_box(&app, "world").origin.y - text_box(&app, "hello").origin.y).0;
    assert!(line > 0.0, "{line}");
    trackpad(&mut app, "start", Some(START));
    trackpad(&mut app, "move", Some(moved(START, 0.0, line)));
    see(&mut app, "Sel 10-10");
    trackpad(&mut app, "end", None);
    trackpad(&mut app, "start", Some(START));
    trackpad(&mut app, "move", Some(moved(START, 0.0, -line)));
    see(&mut app, "Sel 3-3");
    trackpad(&mut app, "end", None);
}

/// The sink keeps the text the trackpad started on while it moves the
/// caret, and holds the text before the caret once it lets go: what the
/// keyboard deletes next is read there.
#[test]
fn on_ios_the_sink_holds_the_text_before_the_caret_once_the_trackpad_lets_go() {
    let mut app = start_on(paragraphs(&["hello", "world"]), Os::Ios, true);
    focus(&mut app);
    keys(&mut app, &["right"; 2]);
    see(&mut app, "Sel 3-3");
    assert_eq!(sink(&app).as_deref(), Some("he"));
    let line = (text_box(&app, "world").origin.y - text_box(&app, "hello").origin.y).0;
    let advance = advance(&app, "hello");
    trackpad(&mut app, "start", Some(START));
    trackpad(&mut app, "move", Some(moved(START, advance * 2.25, line)));
    see(&mut app, "Sel 12-12");
    assert_eq!(sink(&app).as_deref(), Some("he"));
    trackpad(&mut app, "end", None);
    assert_eq!(sink(&app).as_deref(), Some("worl"));
}

/// Past the editor's edge the finger's move goes nowhere: turning back
/// moves the caret at once, as UIKit's floating cursor does at a text
/// view's edge.
#[test]
fn on_ios_the_trackpad_turns_back_at_once_past_the_editors_edge() {
    let mut app = start_on(paragraphs(&["hello"]), Os::Ios, true);
    focus(&mut app);
    keys(&mut app, &["right"; 2]);
    see(&mut app, "Sel 3-3");
    let viewport = viewport(&app);
    let text = text_box(&app, "hello");
    let advance = advance(&app, "hello");
    trackpad(&mut app, "start", Some(START));
    trackpad(&mut app, "move", Some(moved(START, 1000.0, 0.0)));
    see(&mut app, "Sel 6-6");
    // Back from the content box's right edge to just past "hel|lo".
    let back = (viewport.origin.x + viewport.size.width - text.origin.x).0 - advance * 3.25;
    trackpad(&mut app, "move", Some(moved(START, 1000.0 - back, 0.0)));
    see(&mut app, "Sel 4-4");
    trackpad(&mut app, "end", None);
}

/// The caret's opacity as drawn.
fn caret_opacity(app: &Headless) -> f32 {
    app.screen()
        .view_style("id:rich-editor-caret")
        .unwrap()
        .expect("the caret")
        .opacity
}

/// The caret does not blink while the trackpad holds it, as UIKit's, and
/// blinks again once it lets go.
#[test]
fn on_ios_the_caret_holds_still_while_the_trackpad_moves_it() {
    let mut app = start_on(paragraphs(&["hello"]), Os::Ios, true);
    focus(&mut app);
    keys(&mut app, &["right"; 2]);
    see(&mut app, "Sel 3-3");
    trackpad(&mut app, "start", Some(START));
    // Longer than a blink: 530 ms shown, as long hidden.
    for _ in 0..12 {
        assert_eq!(caret_opacity(&app), 1.0);
        app.wait(Duration::from_millis(100)).unwrap();
    }
    trackpad(&mut app, "end", None);
    app.wait_until("the caret blinks", Duration::from_secs(2), |s| {
        s.view_style("id:rich-editor-caret")
            .ok()
            .flatten()
            .is_some_and(|style| style.opacity == 0.0)
    })
    .unwrap();
}

/// The focus leaving the editor ends the gesture, whose end UIKit reports
/// to the input that has the focus then: the sink holds the text before
/// the caret, as after any other move.
#[test]
fn on_ios_a_blur_ends_the_trackpads_gesture() {
    let mut app = start_on(paragraphs(&["hello world"]), Os::Ios, true);
    focus(&mut app);
    keys(&mut app, &["right"; 2]);
    see(&mut app, "Sel 3-3");
    let advance = advance(&app, "hello world");
    trackpad(&mut app, "start", Some(START));
    trackpad(&mut app, "move", Some(moved(START, advance * 3.25, 0.0)));
    see(&mut app, "Sel 6-6");
    for id in 1..4096 {
        app.engine()
            .control()
            .dispatch_event(id, EventKind::Blur, EventPayload::None);
    }
    app.wait(Duration::from_millis(50)).unwrap();
    assert_eq!(sink(&app).as_deref(), Some("hello"));
}

/// While an input method composes, its caret is the composition's: the
/// trackpad leaves the editor's caret where it is.
#[test]
fn on_ios_the_trackpad_leaves_a_composition_alone() {
    let mut app = start_on(paragraphs(&["hello"]), Os::Ios, true);
    focus(&mut app);
    keys(&mut app, &["right"; 2]);
    see(&mut app, "Sel 3-3");
    let advance = advance(&app, "hello");
    compose(&mut app, true, "に");
    trackpad(&mut app, "start", Some(START));
    trackpad(&mut app, "move", Some(moved(START, advance * 2.25, 0.0)));
    trackpad(&mut app, "end", None);
    assert!(app.screen().shows("Sel 3-3"));
}
