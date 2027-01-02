//! A line that goes into a list, or comes out of one, keeps its view: what it
//! holds stays, and a layout animation has it go from where it showed.

use std::{collections::HashMap, sync::Mutex};

use nsh_base::rich_editor::{state::Decoration, view::RichEditorClasses};
use nsh_core::{
    LayoutAnimation, LayoutCurve, LayoutTransition, MountBatch, MountItem, NodeId, Point,
    platform::Locale,
};

use super::*;

/// What a platform has of the views after the batches so far.
#[derive(Default)]
struct Views {
    parents: HashMap<NodeId, NodeId>,
    frames: HashMap<NodeId, Point<Points>>,
    texts: HashMap<NodeId, String>,
    /// Where each view shows as the last animation starts.
    starts: HashMap<NodeId, Point<Points>>,
    /// Views made again while they were there.
    remade: Vec<NodeId>,
    /// Views that go on with the move they are on.
    going_on: Vec<NodeId>,
}

impl Views {
    fn take(&mut self, batch: &MountBatch) {
        let mut starts = self.frames.clone();
        let mut animated = false;
        let mut moves = false;
        let going_on = batch.items.iter().filter_map(|item| match item {
            MountItem::FrameFrom { id, from, .. } if id == from => Some(*id),
            _ => None,
        });
        self.going_on.extend(going_on);
        for item in &batch.items {
            match item {
                MountItem::Create { id, .. } if self.frames.contains_key(id) => {
                    self.remade.push(*id);
                }
                MountItem::Insert { parent, child, .. } => {
                    self.parents.insert(*child, *parent);
                }
                MountItem::LayoutAnimation(a) => {
                    animated = a.update.is_some();
                    moves |= animated;
                }
                MountItem::Frame { id, frame } => {
                    // A view that had no frame takes its first at once.
                    if !animated || !self.frames.contains_key(id) {
                        starts.insert(*id, frame.origin);
                    }
                    self.frames.insert(*id, frame.origin);
                }
                MountItem::Text { id, text, .. } => {
                    self.texts.insert(*id, text.text.to_string());
                }
                MountItem::Delete { id } => {
                    self.parents.remove(id);
                    self.frames.remove(id);
                    self.texts.remove(id);
                }
                _ => {}
            }
        }
        if moves {
            self.starts = starts;
        }
    }

    /// Where the views of `frames` have `id` in the window.
    fn place(&self, frames: &HashMap<NodeId, Point<Points>>, id: NodeId) -> (f32, f32) {
        let (mut x, mut y, mut at) = (0.0, 0.0, Some(id));
        while let Some(id) = at {
            if let Some(origin) = frames.get(&id) {
                x += origin.x.0;
                y += origin.y.0;
            }
            at = self.parents.get(&id).copied();
        }
        (x, y)
    }

    /// The view of the line `text`.
    fn line(&self, text: &str) -> NodeId {
        assert!(self.remade.is_empty(), "made again: {:?}", self.remade);
        let mut found = self.texts.iter().filter(|(_, t)| t.as_str() == text);
        let (id, _) = found
            .next()
            .unwrap_or_else(|| panic!("no view of {text:?}"));
        assert!(found.next().is_none(), "{text:?} has two views");
        *id
    }

    fn shows(&self, text: &str) -> (f32, f32) {
        self.place(&self.frames, self.line(text))
    }

    fn started(&self, text: &str) -> (f32, f32) {
        self.place(&self.starts, self.line(text))
    }

    /// Whether the line, or what it is in, goes on with its move.
    fn goes_on(&self, text: &str) -> bool {
        let mut at = Some(self.line(text));
        while let Some(id) = at {
            if self.going_on.contains(&id) {
                return true;
            }
            at = self.parents.get(&id).copied();
        }
        false
    }
}

/// What an editor's changes move.
#[derive(Clone, Copy, PartialEq)]
enum Moves {
    /// All that changes, as `animate_layout` has it.
    All,
    /// What the editor moves (`ElementRef::animate_layout`).
    Around,
    Nothing,
}

#[derive(Clone, PartialEq, Props)]
struct MovingProps {
    session: Option<EditorSession>,
    all: bool,
    around: bool,
}

/// An editor whose changes move, as an app's that animates them.
#[component]
fn Moving(props: MovingProps) -> impl IntoElement {
    let session = props.session.clone().expect("a session");
    let shown = signal(session.state().doc().to_string());
    let read = session.clone();
    // An item is further in than a line, and a list has room around it.
    let mut classes = RichEditorClasses::default();
    let looks = ["bulletList", "orderedList", "blockquote", "plainList"];
    classes.nodes = Some(
        looks
            .map(|name| (name.to_owned(), "ps-6 py-2".to_owned()))
            .into(),
    );
    let around = element_ref();
    let (moves_all, moves_around) = (props.all, props.around);
    view()
        .child(
            view()
                .element_ref(&around)
                .test_id("editor")
                .w(px(600.0))
                .h(px(400.0))
                .child(
                    rich_editor()
                        .editor(session)
                        .classes(classes)
                        .size_full()
                        .on_change(move |_: &_| {
                            let transition = LayoutTransition::new(LayoutCurve::EaseOut, 200.0);
                            if moves_all {
                                animate_layout(LayoutAnimation {
                                    update: Some(transition),
                                    ..LayoutAnimation::default()
                                });
                            } else if moves_around {
                                around.animate_layout(transition);
                            }
                            shown.set(read.state().doc().to_string());
                        }),
                ),
        )
        .child(text("Ready"))
        .child(text(move || format!("Tree {}", shown.get())))
}

struct App {
    app: Headless,
    views: Arc<Mutex<Views>>,
    session: EditorSession,
}

impl App {
    fn start(content: Vec<Value>) -> App {
        let doc = json!({"type": "doc", "content": content});
        App::open(session(doc), Moves::All, "en")
    }

    fn open(session: EditorSession, moves: Moves, locale: &str) -> App {
        let mounted = session.clone();
        let mut config = EngineConfig {
            viewport: Size::new(px(800.0), px(900.0)),
            clock: nsh_engine::Clock::manual(std::time::SystemTime::now()),
            ..EngineConfig::new(nsh_testing::windowed_root_with::<Moving>(move || {
                MovingProps {
                    session: Some(mounted.clone()),
                    all: moves == Moves::All,
                    around: moves == Moves::Around,
                }
            }))
        };
        config.environment.locale = Locale::parse(locale).unwrap();
        config.environment.os = Os::Linux;
        config.environment.apple_keyboard = false;
        config.environment.idiom = Idiom::Desktop;
        let mut app = Headless::start(config).expect("the engine starts");
        let views: Arc<Mutex<Views>> = Arc::default();
        let into = views.clone();
        app.observe(move |_, batch| into.lock().unwrap().take(batch));
        app.first_render().unwrap();
        app.wait_for("text:Ready").unwrap();
        app.type_text("id:editor", "").unwrap();
        App {
            app,
            views,
            session,
        }
    }

    /// Runs the command `name` on `from..to` of the document.
    fn run(&mut self, name: &str, args: Value, (from, to): (usize, usize)) {
        let schema = self.session.state().schema().clone();
        let select = json!({"position": {"from": from, "to": to}});
        for (name, args) in [("setTextSelection", select), (name, args)] {
            let command = CommandRegistry::builtin().make(name, &args, &schema);
            assert!(self.session.run(&command.unwrap()), "{name}");
        }
        self.sees(&self.session.state().doc().to_string());
    }

    /// The texts that start with one of `marks`, from the top.
    fn marks(&self) -> Vec<String> {
        let views = self.views.lock().unwrap();
        let mut marks: Vec<(f32, String)> = (views.texts.iter())
            .filter(|(_, text)| text.chars().count() <= 2 && !text.chars().all(char::is_alphabetic))
            .map(|(id, text)| (views.place(&views.frames, *id).1, text.clone()))
            .collect();
        marks.sort_by(|a, b| a.0.total_cmp(&b.0));
        marks.into_iter().map(|(_, text)| text).collect()
    }

    fn keys(&mut self, list: &[&str]) {
        keys(&mut self.app, list);
    }

    fn sees(&mut self, tree: &str) {
        see(&mut self.app, &format!("Tree {tree}"));
        self.app.settle();
    }

    /// Scrolls the editor by `by`, as far as it goes.
    fn scrolls(&mut self, by: f32) {
        // It is at that end already.
        let _ = self.app.scroll("id:editor", px(by));
        self.app.settle();
    }

    fn line(&self, text: &str) -> NodeId {
        self.views.lock().unwrap().line(text)
    }

    fn shows(&self, text: &str) -> (f32, f32) {
        self.views.lock().unwrap().shows(text)
    }

    fn started(&self, text: &str) -> (f32, f32) {
        self.views.lock().unwrap().started(text)
    }
}

fn paragraph(text: &str) -> Value {
    json!({"type": "paragraph", "content": [{"type": "text", "text": text}]})
}

fn bullets(items: &[&str]) -> Value {
    let items: Vec<Value> = items
        .iter()
        .map(|t| json!({"type": "listItem", "content": [paragraph(t)]}))
        .collect();
    json!({"type": "bulletList", "content": items})
}

fn near(a: (f32, f32), b: (f32, f32)) -> bool {
    (a.0 - b.0).abs() < 0.6 && (a.1 - b.1).abs() < 0.6
}

#[test]
fn a_line_made_a_list_keeps_its_view_and_goes_from_where_it_showed() {
    let mut app = App::start(vec![paragraph("one"), paragraph("two")]);
    app.app.type_text("id:editor", "-").unwrap();
    app.sees(r#"doc(paragraph("-one"), paragraph("two"))"#);
    let (line, was) = (app.line("-one"), app.shows("-one"));
    app.app.type_text("id:editor", " ").unwrap();
    app.sees(r#"doc(bulletList(listItem(paragraph("one"))), paragraph("two"))"#);
    assert_eq!(app.line("one"), line, "the line's view was made again");
    let (from, to) = (app.started("one"), app.shows("one"));
    assert!(near(from, was), "starts at {from:?}, showed at {was:?}");
    assert!(to.0 > was.0 + 5.0, "stays at {to:?}");
}

#[test]
fn a_line_taken_out_of_a_list_keeps_its_view_and_goes_from_where_it_showed() {
    let mut app = App::start(vec![bullets(&["a", "b", "c"]), paragraph("end")]);
    app.keys(&["end", "right"]);
    let lines = ["a", "b", "c"].map(|t| (t, app.line(t), app.shows(t)));
    app.keys(&["shift+tab"]);
    app.sees(
        r#"doc(bulletList(listItem(paragraph("a"))), paragraph("b"), bulletList(listItem(paragraph("c"))), paragraph("end"))"#,
    );
    for (text, line, was) in lines {
        assert_eq!(app.line(text), line, "{text}'s view was made again");
        let from = app.started(text);
        assert!(
            near(from, was),
            "{text} starts at {from:?}, showed at {was:?}"
        );
    }
    assert!(app.shows("b").0 < lines[1].2.0 - 5.0);
}

#[test]
fn an_item_that_goes_in_and_out_a_level_keeps_its_views() {
    let mut app = App::start(vec![bullets(&["a", "b"]), paragraph("end")]);
    app.keys(&["end", "right"]);
    let (line, flat) = (app.line("b"), app.shows("b"));
    app.keys(&["tab"]);
    app.sees(
        r#"doc(bulletList(listItem(paragraph("a"), bulletList(listItem(paragraph("b"))))), paragraph("end"))"#,
    );
    assert_eq!(app.line("b"), line, "made again going in");
    assert!(near(app.started("b"), flat));
    let deep = app.shows("b");
    assert!(deep.0 > flat.0 + 5.0);
    app.keys(&["shift+tab"]);
    app.sees(
        r#"doc(bulletList(listItem(paragraph("a")), listItem(paragraph("b"))), paragraph("end"))"#,
    );
    assert_eq!(app.line("b"), line, "made again coming out");
    assert!(near(app.started("b"), deep));
    assert!(near(app.shows("b"), flat));
    // Before the first move ends, the second starts where that one is.
    assert!(app.views.lock().unwrap().goes_on("b"));
}

#[test]
fn a_line_that_was_in_a_list_is_edited_and_pressed_where_it_is() {
    let mut app = App::start(vec![bullets(&["abc", "def"]), paragraph("end")]);
    app.keys(&["end", "right", "shift+tab"]);
    app.sees(r#"doc(bulletList(listItem(paragraph("abc"))), paragraph("def"), paragraph("end"))"#);
    let line = app.line("def");
    app.app.type_text("id:editor", "x").unwrap();
    app.sees(r#"doc(bulletList(listItem(paragraph("abc"))), paragraph("xdef"), paragraph("end"))"#);
    assert_eq!(app.line("xdef"), line);
    // The caret goes down and up by where the lines are.
    app.keys(&["down"]);
    app.app.type_text("id:editor", "y").unwrap();
    app.sees(
        r#"doc(bulletList(listItem(paragraph("abc"))), paragraph("xdef"), paragraph("eynd"))"#,
    );
    app.keys(&["up", "up", "home"]);
    app.app.type_text("id:editor", "z").unwrap();
    app.sees(
        r#"doc(bulletList(listItem(paragraph("zabc"))), paragraph("xdef"), paragraph("eynd"))"#,
    );
}

#[test]
fn a_line_taken_away_leaves_no_view() {
    let mut app = App::start(vec![bullets(&["a", "b"]), paragraph("end")]);
    app.keys(&[
        "end",
        "right",
        "shift+tab",
        "shift+end",
        "backspace",
        "backspace",
    ]);
    app.sees(r#"doc(bulletList(listItem(paragraph("a"))), paragraph("end"))"#);
    let views = app.views.lock().unwrap();
    assert!(!views.texts.values().any(|t| t == "b"));
}

#[test]
fn a_line_goes_from_where_it_showed_from_right_to_left() {
    let content = json!({"type": "doc", "content": [bullets(&["a", "b"]), paragraph("end")]});
    let mut app = App::open(session(content), Moves::All, "ar");
    app.keys(&["end", "right"]);
    let (line, flat) = (app.line("b"), app.shows("b"));
    app.keys(&["tab"]);
    app.app.settle();
    assert_eq!(app.line("b"), line);
    assert!(
        near(app.started("b"), flat),
        "{:?} {flat:?}",
        app.started("b")
    );
    let deep = app.shows("b");
    app.keys(&["shift+tab"]);
    app.app.settle();
    assert_eq!(app.line("b"), line);
    assert!(
        near(app.started("b"), deep),
        "{:?} {deep:?}",
        app.started("b")
    );
    assert!(near(app.shows("b"), flat));
}

#[test]
fn a_line_moves_also_when_only_what_is_around_the_editor_does() {
    let content = json!({"type": "doc", "content": [bullets(&["a", "b"]), paragraph("end")]});
    let mut app = App::open(session(content), Moves::Around, "en");
    app.keys(&["end", "right"]);
    let (line, flat) = (app.line("b"), app.shows("b"));
    app.keys(&["tab"]);
    app.app.settle();
    assert_eq!(app.line("b"), line);
    assert!(app.shows("b").0 > flat.0 + 5.0);
    assert!(
        near(app.started("b"), flat),
        "{:?} {flat:?}",
        app.started("b")
    );
}

#[test]
fn a_line_that_does_not_move_is_sent_to_its_place_once() {
    let content = json!({"type": "doc", "content": [bullets(&["a", "b"]), paragraph("end")]});
    let mut app = App::open(session(content), Moves::Nothing, "en");
    app.keys(&["end", "right"]);
    let line = app.line("b");
    app.keys(&["tab"]);
    app.app.settle();
    assert_eq!(app.line("b"), line);
    let views = app.views.lock().unwrap();
    assert!(views.going_on.is_empty());
    assert!(views.starts.is_empty());
}

/// A node view that holds its content in a component of its own.
struct Framed;

#[derive(Clone, PartialEq, Props)]
struct FrameProps {
    children: Children,
}

#[component]
fn Frame(props: FrameProps) -> impl IntoElement {
    view().p(px(7.0)).child(props.children)
}

impl NodeView for Framed {
    fn create(&self, cx: &NodeViewCx, _node: &Node) -> AnyElement {
        frame().children(cx.take_content()).into_element()
    }

    fn update(&self, _node: &Node, _decorations: &[Decoration]) -> bool {
        true
    }

    fn editable_content_slot(&self) -> bool {
        true
    }
}

#[test]
fn a_line_goes_into_a_node_view_and_comes_out_of_it() {
    let editor = session(paragraphs(&["one", "two", "three"]));
    editor.set_node_views(NodeViews::new().with("blockquote", Arc::new(Framed)));
    let mut app = App::open(editor, Moves::All, "en");
    let (line, was) = (app.line("two"), app.shows("two"));
    app.run("wrapIn", json!({"name": "blockquote"}), (7, 7));
    app.sees(r#"doc(paragraph("one"), blockquote(paragraph("two")), paragraph("three"))"#);
    assert_eq!(app.line("two"), line);
    assert!(
        near(app.started("two"), was),
        "{:?} {was:?}",
        app.started("two")
    );
    let inside = app.shows("two");
    assert!(inside.0 > was.0 + 5.0);
    app.run("lift", json!({"name": "blockquote"}), (8, 8));
    app.sees(r#"doc(paragraph("one"), paragraph("two"), paragraph("three"))"#);
    assert_eq!(app.line("two"), line);
    assert!(
        near(app.started("two"), inside),
        "{:?} {inside:?}",
        app.started("two")
    );
    assert!(near(app.shows("two"), was));
}

#[test]
fn the_marks_follow_items_that_go_to_another_kind_of_list() {
    let mut app = App::start(vec![bullets(&["a", "b"]), paragraph("end")]);
    assert_eq!(app.marks(), ["•", "•"]);
    let line = app.line("b");
    app.run(
        "toggleList",
        json!({"listName": "orderedList", "itemName": "listItem"}),
        (3, 8),
    );
    assert_eq!(app.marks(), ["1.", "2."]);
    assert_eq!(app.line("b"), line);
    app.run("sinkListItem", json!({"name": "listItem"}), (8, 8));
    assert_eq!(app.marks(), ["1.", "a."]);
    app.keys(&["ctrl+z"]);
    // Both at once.
    app.sees(
        r#"doc(bulletList(listItem(paragraph("a")), listItem(paragraph("b"))), paragraph("end"))"#,
    );
    assert_eq!(app.marks(), ["•", "•"]);
    assert_eq!(app.line("b"), line);
}

#[test]
fn a_line_that_is_an_item_itself_gets_its_mark() {
    let base = schema();
    let mut spec = base.spec().clone();
    let mut list = NodeSpec::default();
    list.content = Some("paragraph+".into());
    list.group = Some("block".into());
    list.extra = [("listMarker".to_owned(), json!("bullet"))].into();
    spec.nodes.push(("plainList".into(), list));
    let schema = Schema::new(spec).unwrap();
    let doc = schema.node_from_json(&paragraphs(&["one", "two"])).unwrap();
    let config = EditorStateConfig::new(schema.clone())
        .doc(doc)
        .plugins(starter::plugins(&schema));
    let editor = EditorSession::new(EditorState::create(config).unwrap(), NodeViews::new());
    let mut app = App::open(editor, Moves::All, "en");
    app.run("wrapIn", json!({"name": "plainList"}), (2, 2));
    app.sees(r#"doc(plainList(paragraph("one")), paragraph("two"))"#);
    assert_eq!(app.marks(), ["•"]);
    app.run("lift", json!({"name": "plainList"}), (3, 3));
    app.sees(r#"doc(paragraph("one"), paragraph("two"))"#);
    assert!(app.marks().is_empty());
}

#[test]
fn lines_of_a_long_document_are_all_there_after_they_went_into_a_list() {
    let texts: Vec<String> = (0..600).map(|i| format!("line {i}")).collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let mut app = App::open(session(paragraphs(&texts)), Moves::All, "en");
    let list = json!({"listName": "bulletList", "itemName": "listItem"});
    let (first, last) = (app.line("line 0"), app.line("line 3"));
    // Only some that show, then all with those that have no view yet.
    for to in [30, app.session.state().doc().content().size() - 1] {
        app.run("toggleList", list.clone(), (1, to));
        app.scrolls(-100_000.0);
        app.line("line 0");
        if to == 30 {
            assert_eq!((app.line("line 0"), app.line("line 3")), (first, last));
            app.run("toggleList", list.clone(), (3, 30));
            assert_eq!((app.line("line 0"), app.line("line 3")), (first, last));
        }
        app.scrolls(100_000.0);
        app.line("line 599");
    }
}
