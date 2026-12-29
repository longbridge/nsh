//! A `RichEditor` in a zoomed scroll view: the boxes it gives in the root
//! view are where its text shows, a point there finds the text under it, and a
//! drag selects what the pointer goes over.

use nsh_base::rich_editor::view::RichEditorTableMenu;
use nsh_testing::{DragOptions, TouchAction, TouchPointer};

use super::*;

const LINE: &str = "alpha beta gamma delta";

/// A paragraph with its content in a slot, past a bullet.
struct Bulleted;

impl NodeView for Bulleted {
    fn create(&self, cx: &NodeViewCx, _node: &Node) -> AnyElement {
        view()
            .flex_row()
            .child(view().w(px(20.0)).h(px(10.0)))
            .child(view().flex_1().children(cx.take_content()))
            .into_element()
    }

    fn editable_content_slot(&self) -> bool {
        true
    }
}

/// An editor at (20, 20) of a scroll view (`id:page`) at (30, 50): `id:read`
/// shows the caret's box at the last paragraph's third character, that
/// paragraph's box and the position found at that caret; `id:toggle` takes the
/// editor away and back.
#[component]
fn Zoomed(props: HarnessProps) -> impl IntoElement {
    let session = props.session.clone().expect("a session");
    let said = signal(String::new());
    let menu = signal(String::new());
    let selected = signal(String::new());
    let shown = signal(true);
    let query = session.clone();
    view()
        .child(
            scroll()
                .test_id("page")
                .absolute()
                .left(px(30.0))
                .top(px(50.0))
                .w(px(700.0))
                .h(px(600.0))
                .child(view().p(px(20.0)).child(when(
                    move || shown.get(),
                    move || {
                        let changed = session.clone();
                        view().w(px(500.0)).h(px(300.0)).child(
                            rich_editor()
                                .editor(session.clone())
                                .size_full()
                                .on_selection_change(move |_: &_| {
                                    let state = changed.state();
                                    let s = state.selection();
                                    selected.set(format!("Sel {} {}", s.from(), s.to()));
                                })
                                .on_table_menu(move |e: &RichEditorTableMenu| {
                                    menu.set(format!("Menu {}", boxed(e.bounds)));
                                }),
                        )
                    },
                ))),
        )
        .child(
            view()
                .test_id("read")
                .w(px(20.0))
                .h(px(20.0))
                .on_press(move || {
                    let state = query.state();
                    let last = state.doc().last_child().unwrap().node_size();
                    let start = state.doc().content().size() - last;
                    let pos = start + 3;
                    let (Some(caret), Some(node)) =
                        (query.page_coords_at_pos(pos), query.page_node_rect(start))
                    else {
                        return;
                    };
                    let found = query.pos_at_page_coords(Point::new(
                        caret.origin.x,
                        caret.origin.y + caret.size.height * 0.5,
                    ));
                    said.set(format!(
                        "Said {} {} {}",
                        boxed(caret),
                        boxed(node),
                        found.map_or(-1.0, |found| found as f32 - pos as f32),
                    ));
                }),
        )
        .child(
            view()
                .test_id("toggle")
                .w(px(20.0))
                .h(px(20.0))
                .on_press(move || shown.update(|shown| *shown = !*shown)),
        )
        .child(text(move || said.get()))
        .child(text(move || menu.get()))
        .child(text(move || selected.get()))
        .child(text("Ready"))
}

fn boxed(b: Bounds<Points>) -> String {
    let (at, size) = (b.origin, b.size);
    format!("{} {} {} {}", at.x.0, at.y.0, size.width.0, size.height.0)
}

fn start_zoomed(session: EditorSession, os: Os, idiom: Idiom) -> Headless {
    let mut config = EngineConfig {
        viewport: Size::new(px(800.0), px(900.0)),
        ..EngineConfig::new(nsh_testing::windowed_root_with::<Zoomed>(move || {
            HarnessProps {
                session: Some(session.clone()),
            }
        }))
    };
    config.environment.os = os;
    config.environment.apple_keyboard = os == Os::Ios;
    config.environment.idiom = idiom;
    let mut app = Headless::start(config).expect("the engine starts");
    see(&mut app, "Ready");
    app.idle(Duration::from_millis(300)).unwrap();
    app
}

fn zoom(app: &mut Headless, scale: f32) {
    let page = app.screen().id("id:page").unwrap();
    app.engine().control().zoom(page, scale);
    app.idle(Duration::from_millis(400)).unwrap();
}

fn numbers<const N: usize>(app: &Headless, name: &str) -> [f32; N] {
    let texts = app.screen().texts();
    let said = texts
        .iter()
        .find_map(|t| t.trim().strip_prefix(name))
        .unwrap_or_else(|| panic!("no {name}"));
    let said: Vec<f32> = said.split(' ').map(|n| n.parse().unwrap()).collect();
    said.try_into().unwrap()
}

fn read(app: &mut Headless) -> [f32; 9] {
    app.press("id:read").unwrap();
    app.idle(Duration::from_millis(100)).unwrap();
    numbers(app, "Said ")
}

/// What [`read`] gives at `scale`, from what it gave without a zoom: the
/// scroll view at (30, 50) grows from its top left.
fn at_zoom(plain: [f32; 9], scale: f32) -> [f32; 9] {
    let mut out = plain;
    for b in [0, 4] {
        out[b] = 30.0 + (plain[b] - 30.0) * scale;
        out[b + 1] = 50.0 + (plain[b + 1] - 50.0) * scale;
        out[b + 2] *= scale;
        out[b + 3] *= scale;
    }
    out[8] = 0.0;
    out
}

fn assert_near(now: &[f32], expected: &[f32], what: &str) {
    assert!(
        now.iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.05),
        "{what}: {now:?}, not {expected:?}"
    );
}

fn lines() -> EditorSession {
    let schema = schema();
    let doc = schema.node_from_json(&paragraphs(&[LINE, LINE])).unwrap();
    let state = EditorState::create(
        EditorStateConfig::new(schema.clone())
            .doc(doc)
            .plugins(starter::plugins(&schema)),
    )
    .unwrap();
    // The second paragraph's text is placed by measured positions.
    EditorSession::new(
        state,
        NodeViews::new().with("paragraph", Arc::new(Bulleted)),
    )
}

#[test]
fn boxes_and_points_in_the_root_view_are_where_the_zoomed_text_shows() {
    let mut app = start_zoomed(lines(), Os::Linux, Idiom::Desktop);
    let plain = read(&mut app);
    assert_near(&plain, &at_zoom(plain, 1.0), "plain");
    for scale in [2.0, 0.5, 1.0] {
        zoom(&mut app, scale);
        let now = read(&mut app);
        assert_near(&now, &at_zoom(plain, scale), &format!("at {scale}"));
    }
}

#[test]
fn an_editor_mounted_in_a_zoomed_view_has_its_boxes_where_its_text_shows() {
    let mut app = start_zoomed(lines(), Os::Linux, Idiom::Desktop);
    let plain = read(&mut app);
    for scale in [2.0, 0.5] {
        app.press("id:toggle").unwrap();
        zoom(&mut app, scale);
        app.press("id:toggle").unwrap();
        app.idle(Duration::from_millis(300)).unwrap();
        let now = read(&mut app);
        assert_near(&now, &at_zoom(plain, scale), &format!("mounted at {scale}"));
        zoom(&mut app, 1.0);
        let now = read(&mut app);
        assert_near(&now, &at_zoom(plain, 1.0), &format!("from {scale} to 1"));
    }
}

/// The pointer goes `scale` times as far on the page for the same text. (The
/// headless pointer's page points are the layout's, so only its way counts.)
#[test]
fn a_drag_selects_what_the_pointer_goes_over_at_every_zoom() {
    let mut selections = Vec::new();
    for scale in [1.0, 2.0, 0.5] {
        let mut app = start_zoomed(session(paragraphs(&[LINE])), Os::Linux, Idiom::Desktop);
        zoom(&mut app, scale);
        let advance = char_point(&app, LINE, 1).x - char_point(&app, LINE, 0).x;
        // The middle of the line's view is past its text.
        let line = app
            .screen()
            .layout(&format!("text:{LINE}"))
            .unwrap()
            .unwrap()
            .bounds;
        let to_char_4 = advance * 4.2 - line.size.width * 0.5;
        app.drag(
            &format!("text:{LINE}"),
            Point::new(to_char_4 * scale, px(0.0)),
            DragOptions::default(),
        )
        .unwrap();
        app.idle(Duration::from_millis(100)).unwrap();
        selections.push(numbers::<2>(&app, "Sel "));
    }
    let all = [5.0, LINE.len() as f32 + 1.0];
    assert_eq!(selections, [all; 3]);
}

/// A touch selection's menu goes over it, and its handle follows the finger.
#[test]
fn a_touch_selection_follows_the_finger_at_every_zoom() {
    let mut plain_menu = None;
    for scale in [1.0, 2.0, 0.5] {
        let mut app = start_zoomed(session(paragraphs(&[LINE])), Os::Ios, Idiom::Phone);
        zoom(&mut app, scale);
        let at = char_point(&app, LINE, 7);
        app.long_press_at(&format!("text:{LINE}"), at).unwrap();
        assert_eq!(numbers::<2>(&app, "Sel "), [7.0, 11.0], "at {scale}");
        // The menu's box goes around the finger as the word does.
        let line = app
            .screen()
            .layout(&format!("text:{LINE}"))
            .unwrap()
            .unwrap()
            .bounds;
        let finger = line.origin + at;
        let menu = app
            .screen()
            .commands()
            .iter()
            .rev()
            .find_map(|(_, c)| match c {
                nsh_core::Command::OpenEditMenu { bounds, .. } => Some(*bounds),
                _ => None,
            });
        let menu = menu.expect("the edit menu");
        let around = Bounds::new(
            (menu.origin - finger) * scale.recip(),
            menu.size * scale.recip(),
        );
        let around = [
            around.origin.x.0,
            around.origin.y.0,
            around.size.width.0,
            around.size.height.0,
        ];
        let plain = *plain_menu.get_or_insert(around);
        assert_near(&around, &plain, &format!("the menu at {scale}"));
        let advance = char_point(&app, LINE, 1).x - char_point(&app, LINE, 0).x;
        let (handle, bounds) = end_handle(&app);
        let down = Point::new(bounds.size.width * 0.5, bounds.size.height * 0.5);
        let to = |chars: f32| Point::new(down.x + advance * (chars * scale), down.y);
        app.touch(&[TouchPointer::new(
            1,
            vec![
                TouchAction::Down {
                    target: format!("view:{handle}"),
                    position: Some(down),
                },
                TouchAction::Move { position: to(2.0) },
                TouchAction::Move { position: to(6.0) },
                TouchAction::Up,
            ],
        )])
        .unwrap();
        app.idle(Duration::from_millis(100)).unwrap();
        assert_eq!(numbers::<2>(&app, "Sel "), [7.0, 17.0], "at {scale}");
    }
}

/// A table's grip gives its box, and a column's edge follows the pointer.
#[test]
fn a_tables_handles_go_by_the_zoom() {
    use super::tables::{activate_first_cell, column_bands, drag_band, grip, table_session};

    let mut widths = Vec::new();
    let mut plain = None;
    for scale in [1.0, 2.0, 0.5] {
        let session = table_session();
        let mut app = start_zoomed(session.clone(), Os::Linux, Idiom::Desktop);
        zoom(&mut app, scale);
        activate_first_cell(&mut app);
        let (id, b) = grip(app.screen(), true).unwrap();
        let center = Point::new(b.size.width * 0.5, b.size.height * 0.5);
        app.press_at(&format!("view:{id}"), center).unwrap();
        app.idle(Duration::from_millis(100)).unwrap();
        // Its box around the press grows as the grip does.
        let press = b.origin + center;
        let [x, y, w, h] = numbers(&app, "Menu ");
        let around = [
            (x - press.x.0) / scale,
            (y - press.y.0) / scale,
            w / scale,
            h / scale,
        ];
        let plain = *plain.get_or_insert(around);
        assert_eq!(plain[2..], [24.0, 12.0]);
        assert_near(&around, &plain, &format!("at {scale}"));
        let (_, band) = column_bands(app.screen()).swap_remove(0);
        drag_band(&mut app, 0, 40.0 * scale);
        app.idle(Duration::from_millis(100)).unwrap();
        widths.push((
            band.origin.x,
            column_width(&session.state().doc().to_json()),
        ));
    }
    assert!(widths[0].1.is_some(), "a column was sized");
    assert_eq!(widths, [widths[0]; 3]);
}

/// The first column width set in `node`.
fn column_width(node: &Value) -> Option<i64> {
    match node {
        Value::Object(fields) => match fields.get("colwidth").and_then(|w| w[0].as_i64()) {
            Some(width) => Some(width),
            None => fields.values().find_map(column_width),
        },
        Value::Array(items) => items.iter().find_map(column_width),
        _ => None,
    }
}

/// Both measurements of a paragraph's slot are of one zoom, and so is the
/// editor's place.
#[test]
fn an_editor_zoomed_while_it_is_measured_has_its_boxes_where_its_text_shows() {
    use crate::zoomed_popups::LateTurns;
    const READ: usize = 0;
    const TOGGLE: usize = 1;

    let session = lines();
    let mut app = LateTurns::start(&nsh_core::element::Root::new::<Zoomed>(move || {
        HarnessProps {
            session: Some(session.clone()),
        }
    }));
    let plain: [f32; 9] = app.read(READ);
    assert_near(&plain, &at_zoom(plain, 1.0), "plain");
    // However many turns after it is made the last zoom comes.
    for turns in 0..8 {
        for (scale, committed) in [(2.0, true), (0.5, true), (2.0, false), (0.5, false)] {
            app.toggle(TOGGLE);
            app.press_and_zoom(TOGGLE, turns, scale, committed);
            let now: [f32; 9] = app.read(READ);
            assert_near(
                &now,
                &at_zoom(plain, scale),
                &format!("at {scale}, {turns} turns after, committed {committed}"),
            );
        }
    }
}

/// How far a hand shakes does not depend on the zoom: a grip moved less than
/// 4 points in the root view opens its menu, and moves nothing.
#[test]
fn a_tables_grip_tells_a_press_from_a_drag_by_the_way_in_the_root_view() {
    use super::tables::{activate_first_cell, grip, table_session};

    let pull = |scale: f32, column: bool, along: f32, across: f32| {
        let session = table_session();
        let mut app = start_zoomed(session.clone(), Os::Linux, Idiom::Desktop);
        activate_first_cell(&mut app);
        zoom(&mut app, scale);
        let before = session.state().doc().to_json();
        let (id, _) = grip(app.screen(), column).unwrap();
        let by = match column {
            true => Point::new(px(along), px(across)),
            false => Point::new(px(across), px(along)),
        };
        app.drag(&format!("view:{id}"), by, DragOptions::default())
            .unwrap();
        app.idle(Duration::from_millis(100)).unwrap();
        let texts = app.screen().texts();
        (
            texts.iter().any(|t| t.trim().starts_with("Menu ")),
            session.state().doc().to_json() != before,
        )
    };
    for column in [true, false] {
        for scale in [1.0, 2.0, 0.5] {
            for (by, menu) in [(3.0, true), (5.0, false)] {
                assert_eq!(
                    pull(scale, column, by, 0.0),
                    (menu, false),
                    "column {column}, {by} at {scale}"
                );
            }
        }
        // So small that 3 points are past the next column or row: a drag, by
        // its way across, but not along yet. A little more moves it.
        let moved = |along| pull(0.01, column, along, 5.0);
        assert_eq!(moved(3.0), (false, false), "column {column}");
        assert_eq!(moved(5.0), (false, true), "column {column}");
    }
}

/// Android's insertion handle: the caret follows the finger.
#[test]
fn an_insertion_handle_follows_the_finger_at_every_zoom() {
    let mut plain = None;
    for scale in [1.0, 2.0, 0.5] {
        let mut app = start_zoomed(session(paragraphs(&[LINE])), Os::Android, Idiom::Phone);
        zoom(&mut app, scale);
        let at = char_point(&app, LINE, 2);
        app.press_at(&format!("text:{LINE}"), at).unwrap();
        let (knob, handle) = super::touch::caret_handle(&app).expect("the handle");
        let [caret, _] = numbers::<2>(&app, "Sel ");
        let down = knob.origin - handle.bounds.origin
            + Point::new(knob.size.width * 0.5, knob.size.height * 0.5);
        let advance = char_point(&app, LINE, 1).x - char_point(&app, LINE, 0).x;
        let to = |chars: f32| TouchAction::Move {
            position: Point::new(down.x + advance * (chars * scale), down.y),
        };
        app.touch(&[TouchPointer::new(
            1,
            vec![
                TouchAction::Down {
                    target: format!("view:{}", handle.id),
                    position: Some(down),
                },
                to(3.0),
                to(6.0),
                TouchAction::Up,
            ],
        )])
        .unwrap();
        app.idle(Duration::from_millis(100)).unwrap();
        let moved = numbers::<2>(&app, "Sel ");
        assert_eq!(moved, [caret + 6.0; 2], "at {scale}");
        assert_eq!(moved, *plain.get_or_insert(moved), "at {scale}");
    }
}

/// A block an app's handle moves drops where the pointer is.
#[test]
fn a_moved_block_drops_where_the_pointer_is_at_every_zoom() {
    let texts = ["one", "two", "three", "four", "five"];
    for scale in [1.0, 2.0, 0.5] {
        let session = session(paragraphs(&texts));
        let mut app = start_zoomed(session.clone(), Os::Linux, Idiom::Desktop);
        let [.., last_y, _, height, _] = read(&mut app);
        let pitch = (last_y - 70.0) / 4.0;
        zoom(&mut app, scale);
        // A point `y` below the editor's top, as laid out.
        let at = |y: f32| {
            Point::new(
                px(30.0 + (20.0 + 5.0) * scale),
                px(50.0 + (20.0 + y) * scale),
            )
        };
        session.drag_block(0, at(height * 0.5));
        app.idle(Duration::from_millis(50)).unwrap();
        // Over the lower half of the second block, then of the third.
        for block in [1.0, 2.0] {
            session.drag_to(at(pitch * block + height * 0.8));
            app.idle(Duration::from_millis(50)).unwrap();
        }
        session.end_drag();
        app.idle(Duration::from_millis(100)).unwrap();
        let doc = session.state().doc().to_json();
        let now: Vec<&str> = doc["content"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["content"][0]["text"].as_str().unwrap())
            .collect();
        assert_eq!(now, ["two", "three", "one", "four", "five"], "at {scale}");
    }
}

/// Asked for boxes in each turn while what is around it zooms or scrolls, the
/// editor answers with where its text shows once that ends: a request does
/// not end the measurement the one before it began.
#[test]
fn an_editor_asked_each_turn_while_it_moves_has_its_boxes_where_its_text_shows() {
    use crate::zoomed_popups::LateTurns;
    const READ: usize = 0;

    let start = || {
        let session = lines();
        LateTurns::start(&nsh_core::element::Root::new::<Zoomed>(move || {
            HarnessProps {
                session: Some(session.clone()),
            }
        }))
    };
    for committed in [false, true] {
        for turns in [1, 2, 3, 8] {
            let what = format!("{turns} turns, committed {committed}");
            let mut app = start();
            let plain: [f32; 9] = app.read(READ);
            app.press_each_turn(READ, turns, committed, |core, page, turn| {
                core.set_zoom(page, 1.0 + turn as f32 / 8.0);
            });
            let _: [f32; 9] = app.read(READ);
            let now: [f32; 9] = app.read(READ);
            let scale = 1.0 + turns as f32 / 8.0;
            assert_near(&now, &at_zoom(plain, scale), &format!("zoomed, {what}"));

            let mut app = start();
            let mut want: [f32; 9] = app.read(READ);
            app.press_each_turn(READ, turns, committed, |core, page, turn| {
                core.set_scroll_offset(page, Point::new(px(0.0), px(turn as f32)), u32::MAX);
            });
            let _: [f32; 9] = app.read(READ);
            let now: [f32; 9] = app.read(READ);
            // The caret's top and the paragraph's.
            want[1] -= turns as f32;
            want[5] -= turns as f32;
            assert_near(&now, &want, &format!("scrolled, {what}"));
        }
    }
}

/// A block an app's handle moves drops where the pointer is, the editor
/// scrolled since it last knew where its content is.
#[test]
fn a_moved_block_drops_where_the_pointer_is_after_a_scroll() {
    let texts: Vec<String> = (0..30).map(|i| format!("row {i}")).collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let session = session(paragraphs(&texts));
    let mut app = start_zoomed(session.clone(), Os::Linux, Idiom::Desktop);
    let top = |app: &Headless, text: &str| {
        let line = app.screen().layout(&format!("text:{text}"));
        line.unwrap().unwrap().bounds.origin.y
    };
    let before = top(&app, "row 6");
    app.scroll("text:row 6", px(60.0)).unwrap();
    app.idle(Duration::from_millis(300)).unwrap();
    let scrolled = before - top(&app, "row 6");
    assert!(scrolled > px(40.0), "scrolled by {scrolled:?}");
    // Over the lower part of row 6, where it shows now.
    let at = |y: Points| Point::new(px(60.0), y);
    let row = session.state().doc().child(0).node_size();
    let (from, over) = (
        top(&app, "row 4") + px(5.0),
        top(&app, "row 6") + (top(&app, "row 7") - top(&app, "row 6")) * 0.6,
    );
    // All in one turn: the editor measures no sooner than after it.
    session.drag_block(row * 4, at(from));
    session.drag_to(at(over));
    session.end_drag();
    app.idle(Duration::from_millis(100)).unwrap();
    let doc = session.state().doc().clone();
    let now: Vec<String> = (3..9).map(|i| doc.child(i).text_content()).collect();
    assert_eq!(now, ["row 3", "row 5", "row 6", "row 4", "row 7", "row 8"]);
}

/// An app's handle held past the bottom scrolls the editor on, though the
/// app says again where the pointer is.
#[test]
fn a_handle_held_past_the_edge_keeps_scrolling() {
    let texts: Vec<String> = (0..60).map(|i| format!("row {i}")).collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let session = session(paragraphs(&texts));
    let mut app = start_zoomed(session.clone(), Os::Linux, Idiom::Desktop);
    let top = |app: &Headless| {
        let line = app.screen().layout("text:row 5");
        line.unwrap().unwrap().bounds.origin.y
    };
    let before = top(&app);
    // The editor shows down to 370.
    session.drag_block(0, Point::new(px(60.0), px(75.0)));
    for _ in 0..3 {
        session.drag_to(Point::new(px(60.0), px(368.0)));
        app.idle(Duration::from_millis(20)).unwrap();
    }
    app.wait(Duration::from_millis(400)).unwrap();
    let after = top(&app);
    session.end_drag();
    assert!(after < before - px(100.0), "{before:?}, then {after:?}");
}

/// A zoom while a finger holds a handle does not move what the finger went
/// over: its way counts by the zoom it took the handle at.
#[test]
fn a_held_handle_goes_by_the_zoom_it_was_taken_at() {
    let held = |app: &mut Headless, handle: nsh_core::NodeId, down: Point<Points>, way: Points| {
        let control = app.engine().control();
        let page = app.screen().id("id:page").unwrap();
        let zooms = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            control.zoom(page, 2.0);
        });
        let to = |way: Points| TouchAction::Move {
            position: Point::new(down.x + way, down.y),
        };
        app.touch(&[TouchPointer::new(
            1,
            vec![
                TouchAction::Down {
                    target: format!("view:{handle}"),
                    position: Some(down),
                },
                to(way * 0.5),
                TouchAction::Pause {
                    duration: Some(Duration::from_millis(900)),
                },
                to(way),
                TouchAction::Up,
            ],
        )])
        .unwrap();
        zooms.join().unwrap();
        app.idle(Duration::from_millis(100)).unwrap();
    };
    let advance = |app: &Headless| char_point(app, LINE, 1).x - char_point(app, LINE, 0).x;

    let mut app = start_zoomed(session(paragraphs(&[LINE])), Os::Ios, Idiom::Phone);
    let at = char_point(&app, LINE, 7);
    app.long_press_at(&format!("text:{LINE}"), at).unwrap();
    let (handle, bounds) = end_handle(&app);
    let down = Point::new(bounds.size.width * 0.5, bounds.size.height * 0.5);
    let way = advance(&app) * 6.0;
    held(&mut app, handle, down, way);
    assert_eq!(numbers::<2>(&app, "Sel "), [7.0, 17.0], "a selection's end");

    let mut app = start_zoomed(session(paragraphs(&[LINE])), Os::Android, Idiom::Phone);
    let at = char_point(&app, LINE, 2);
    app.press_at(&format!("text:{LINE}"), at).unwrap();
    let (knob, handle) = super::touch::caret_handle(&app).expect("the handle");
    let [caret, _] = numbers::<2>(&app, "Sel ");
    let down = knob.origin - handle.bounds.origin
        + Point::new(knob.size.width * 0.5, knob.size.height * 0.5);
    let way = advance(&app) * 6.0;
    held(&mut app, handle.id, down, way);
    assert_eq!(numbers::<2>(&app, "Sel "), [caret + 6.0; 2], "the caret");
}

/// The handle at a touch selection's end: its knob is below its line, in a
/// slot of the handle.
fn end_handle(app: &Headless) -> (nsh_core::NodeId, Bounds<Points>) {
    let nodes = app.screen().layout_nodes();
    let parent = |id| nodes.iter().find(|n| n.id == id).unwrap();
    let knob = nodes
        .iter()
        .filter(|n| n.bounds.size == Size::new(px(10.0), px(10.0)))
        .max_by(|a, b| a.bounds.origin.y.0.total_cmp(&b.bounds.origin.y.0))
        .expect("the end's knob");
    let handle = parent(parent(knob.parent).parent);
    (handle.id, handle.bounds)
}
