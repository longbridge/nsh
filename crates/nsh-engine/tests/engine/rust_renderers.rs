//! Render functions of Rust components (`Option<Renderer<T>>` props)
//! through an engine: the app's TSX function renders each key the view
//! places, under the component's context; a new value renders it again, a
//! key that leaves and the component going release what was rendered. One
//! that throws reports its error and renders nothing.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

use crossbeam_channel::{Receiver, Sender};
use nsh_core::{
    MountBatch, MountItem,
    element::{
        CallbackHandle, JsHost, JsIn, JsOwned, PropError, Registry, Rendered, Renderer, TsTypes,
        dynamic,
    },
    prelude::*,
};
use nsh_engine::MountSink;

/// Renders each item (`key:label`) with the app's function, keyed by its
/// key.
#[derive(Default)]
pub(crate) struct Shelf;

#[derive(Clone, PartialEq, Props)]
pub(crate) struct ShelfProps {
    /// The items, `key:label`.
    #[prop(default)]
    items: nsh_core::element::Prop<Vec<String>>,
    /// Renders an item's label.
    render_item: nsh_core::element::Prop<Option<Renderer<String>>>,
}

fn split(item: &str) -> (String, String) {
    let (key, label) = item.split_once(':').unwrap_or((item, item));
    (key.to_owned(), label.to_owned())
}

impl Component for Shelf {
    type Props = ShelfProps;
    type Event = NoEvent;

    fn view(props: ShelfProps, _: Scope<NoEvent>) -> impl IntoElement {
        view().child(each(
            props.items,
            |item: &String| split(item).0,
            move |item, _| {
                view().child(dynamic(move || -> Option<Rendered> {
                    let (key, label) = split(&item.get());
                    props.render_item.get().map(|r| r.render(key, label).p_1())
                }))
            },
        ))
    }
}

/// A popup's list: a scroll view as long as its rows (up to 300 pt), the
/// rows in its viewport, each drawn by the app's function.
#[derive(Default)]
pub(crate) struct Picker;

#[derive(Clone, PartialEq, Props)]
pub(crate) struct PickerProps {
    /// The items, `key:label`.
    #[prop(default)]
    items: nsh_core::element::Prop<Vec<String>>,
    /// Renders an item's label.
    render_item: nsh_core::element::Prop<Option<Renderer<String>>>,
}

impl Component for Picker {
    type Props = PickerProps;
    type Event = NoEvent;

    fn view(props: PickerProps, _: Scope<NoEvent>) -> impl IntoElement {
        let (items, render) = (props.items, props.render_item);
        view().max_h(px(300.0)).child(
            scroll().flex_shrink(1.0).min_h(px(0.0)).child(
                list(
                    move || items.with(Vec::len),
                    move |at| {
                        view().child(dynamic(move || -> Option<Rendered> {
                            let (key, label) = items.with(|i| split(&i[at.index()]));
                            render.get().map(|r| r.render(key, label))
                        }))
                    },
                )
                .viewport(ListViewport::Parent),
            ),
        )
    }
}

/// A function component the app gives, held as a value of its own rather
/// than as a renderer (as a rich editor holds its node views).
#[derive(Clone)]
pub(crate) struct CardFn(Rc<dyn CallbackHandle>);

impl PartialEq for CardFn {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl JsValue for CardFn {
    fn ts_type(_: &mut TsTypes) -> String {
        "(props: { label: string }) => JSX.Element".to_owned()
    }

    fn from_js(value: JsIn<'_>) -> Result<Self, PropError> {
        let func = value.host().callback(value.raw());
        func.map(Self)
            .ok_or_else(|| value.expected("a component function"))
    }

    fn to_js<'a>(&self, host: &'a dyn JsHost) -> Result<JsOwned<'a>, PropError> {
        let func = self.0.value(host).unwrap_or_else(|| host.undefined());
        Ok(JsOwned::new(host, func))
    }
}

/// The props a [`CardFn`] reads.
#[derive(Clone, PartialEq, nsh_core::element::JsObject)]
pub(crate) struct CardValue {
    label: String,
}

/// The host of the app's `Cards`: the first view its JS makes.
const CARDS_HOST: u32 = 2;

/// A list whose rows are 80 pt of the component's own (`row <key>`) and,
/// under them, what the app draws.
#[derive(Default)]
pub(crate) struct Cards;

#[derive(Clone, PartialEq, Props)]
pub(crate) struct CardsProps {
    /// The items, `key:label`.
    #[prop(default)]
    items: nsh_core::element::Prop<Vec<String>>,
    /// Renders an item's label.
    render_item: nsh_core::element::Prop<Option<Renderer<String>>>,
    /// Renders an item's label, in place of `render_item`.
    card: nsh_core::element::Prop<Option<CardFn>>,
}

impl Component for Cards {
    type Props = CardsProps;
    type Event = NoEvent;

    fn view(props: CardsProps, _: Scope<NoEvent>) -> impl IntoElement {
        let CardsProps {
            items,
            render_item,
            card,
        } = props;
        view().h(px(600.0)).child(
            list(
                move || items.with(Vec::len),
                move |at| {
                    let item = move || items.with(|i| split(&i[at.index()]));
                    view()
                        .child(
                            view()
                                .h(px(80.0))
                                .child(text(move || format!("row {}", item().0))),
                        )
                        .child(dynamic(move || -> Option<Rendered> {
                            let (key, label) = item();
                            if let Some(CardFn(func)) = card.get() {
                                let card = Renderer::__js_fn("card", CARDS_HOST, func);
                                return Some(card.render(key, CardValue { label }));
                            }
                            render_item.get().map(|r| r.render(key, label))
                        }))
                },
            )
            .flex_1(),
        )
    }
}

fn registry() -> Registry {
    let mut r = Registry::ui_set("test/renders");
    r.register::<Shelf>();
    r.register::<Picker>();
    r.register::<Cards>();
    r
}

const APP: &str = r#"import { context, mount, signal, Text, View } from "nsh";
import { Shelf } from "test/renders";

const Label = context("plain");
const items = signal(["a:Apple", "b:Banana"]);
const shown = signal(true);
const done = signal(false);
const steps = [
  () => items.set(["a:Avocado", "b:Banana"]),
  () => items.set(["b:Banana"]),
  () => shown.set(false),
  () => done.set(true),
];
steps.forEach((step, i) => setTimeout(step, 150 * (i + 1)));

mount(() => (
  <Label.Provider value="ctx">
    <View>
      <If when={shown()}>
        <Shelf items={items()} renderItem={(label) => <Text>{`${Label()} ${label}`}</Text>} />
      </If>
      <If when={done()}>
        <Text>end</Text>
      </If>
    </View>
  </Label.Provider>
));
"#;

/// The batches until one shows `wanted` (or 5 s).
fn until_text(rx: &Receiver<MountBatch>, wanted: &str) -> Vec<MountBatch> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut out = Vec::new();
    while let Ok(batch) = rx.recv_deadline(deadline) {
        let found = batch
            .items
            .iter()
            .any(|i| matches!(i, MountItem::Text { text, .. } if text.text == wanted));
        out.push(batch);
        if found {
            break;
        }
    }
    out
}

#[test]
fn the_apps_function_renders_each_key_and_lets_it_go() {
    renders_each_key_and_lets_it_go(APP);
}

/// Keys holding a NUL are keys like the others: each renders its own value
/// and lets it go.
#[test]
fn keys_holding_a_nul_render_and_go_as_others() {
    let app = APP
        .replace("\"a:", "\"a\\u0000x:")
        .replace("\"b:", "\"a\\u0000y:");
    assert!(app.contains("a\\u0000y:Banana"));
    renders_each_key_and_lets_it_go(&app);
}

/// Runs `app` ([`APP`] or one with other keys): the three values render
/// under the component's context, a key's new value into the holder of
/// its old one, and nothing of them is left.
fn renders_each_key_and_lets_it_go(app: &str) {
    let (_engine, rx) = crate::rust_classes::start(app, vec![registry()]);
    let mut batches = until_text(&rx, "end");
    // (nshs lets the views go when it collects them, a moment later.)
    let live = |batches: &[MountBatch]| {
        let mut live = HashSet::new();
        for item in batches.iter().flat_map(|b| &b.items) {
            match item {
                MountItem::Text { id, .. } => {
                    live.insert(*id);
                }
                MountItem::Delete { id } => {
                    live.remove(id);
                }
                _ => {}
            }
        }
        live.len()
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while live(&batches) > 1
        && let Ok(batch) = rx.recv_deadline(deadline)
    {
        batches.push(batch);
    }
    let items = || batches.iter().flat_map(|b| &b.items);
    let texts: Vec<&str> = items()
        .filter_map(|i| match i {
            MountItem::Text { text, .. } => Some(text.text.as_str()),
            _ => None,
        })
        .collect();
    // Under the component's context.
    for wanted in ["ctx Apple", "ctx Banana", "ctx Avocado", "end"] {
        assert!(texts.contains(&wanted), "{wanted}: {texts:?}");
    }
    // Holders: JS's views (even ids) placed in the core's placeholders
    // (odd ids, the root's aside).
    let holders: HashSet<u32> = items()
        .filter_map(|i| match i {
            MountItem::Insert { parent, child, .. }
                if *parent != nsh_core::ROOT_ID && parent % 2 == 1 && child % 2 == 0 =>
            {
                Some(*child)
            }
            _ => None,
        })
        .collect();
    // One holder per key: Avocado, key `a`'s new value, renders into
    // Apple's holder.
    assert_eq!(holders.len(), 2, "a (Apple, then Avocado), b (Banana)");
    // Nothing of them is left: every view made is deleted but the end's.
    let mut live = HashSet::new();
    for item in items() {
        match item {
            MountItem::Create { id, .. } => {
                live.insert(*id);
            }
            MountItem::Delete { id } => {
                live.remove(id);
            }
            _ => {}
        }
    }
    assert!(
        holders.iter().all(|h| !live.contains(h)),
        "holders left: {live:?}"
    );
    let shown: Vec<_> = items()
        .filter_map(|i| match i {
            MountItem::Text { id, .. } if live.contains(id) => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(shown.len(), 1, "only the end is left: {live:?}");
}

const PICKER: &str = r#"import { mount, Text } from "nsh";
import { Picker } from "test/renders";

mount(() => (
  <Picker items={["a:Apple", "b:Banana"]} renderItem={(label) => <Text>{`R ${label}`}</Text>} />
));
"#;

#[test]
fn a_lists_rows_drawn_by_the_app_show_in_a_view_sized_by_them() {
    let (_engine, rx) = crate::rust_classes::start(PICKER, vec![registry()]);
    let mut batches = until_text(&rx, "R Banana");
    // And whatever the commits after it settle.
    while let Ok(batch) = rx.recv_timeout(Duration::from_millis(300)) {
        batches.push(batch);
    }
    let items = || batches.iter().flat_map(|b| &b.items);
    let scroll = items()
        .find_map(|i| match i {
            MountItem::Create {
                id,
                kind: nsh_core::ViewKind::Scroll,
            } => Some(*id),
            _ => None,
        })
        .expect("the scroll view");
    let height = |id: u32| {
        items().fold(None, |last, i| match i {
            MountItem::Frame { id: f, frame } if *f == id => Some(frame.size.height.0),
            _ => last,
        })
    };
    // The rows are laid out with what the app drew, and the scroll view
    // around them is as long as they are.
    let mut rows = 0.0;
    for wanted in ["R Apple", "R Banana"] {
        let text = items()
            .find_map(|i| match i {
                MountItem::Text { id, text, .. } if text.text == wanted => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{wanted} is shown"));
        let h = height(text).unwrap_or_else(|| panic!("{wanted} is placed"));
        assert!(h > 0.0, "{wanted}: {h}");
        rows += h;
    }
    let scroll = height(scroll).expect("the scroll view is placed");
    assert!(
        scroll >= rows,
        "the scroll view: {scroll}, the rows: {rows}"
    );
}

const REUSE_APP: &str = r#"import { cleanup, mount, signal, Text, View } from "nsh";
import { Shelf } from "test/renders";

const items = signal(["a:First"]);
let cleaned = 0;
let nextLocal = 0;

// One after the other: both would be due at once after a slow start.
setTimeout(() => {
  items.set(["a:Second"]);
  setTimeout(() => items.set(["a:Third"]), 120);
}, 120);

mount(() => (
  <Shelf
    items={items()}
    renderItem={(label) => {
      const local = signal(0);
      if (label === "First") local.set(99);
      const seenLocal = local();
      const id = ++nextLocal;
      cleanup(() => {
        cleaned += 1;
      });
      return (
        <View class="p-1">
          <Text>{`${label} c=${cleaned} l=${seenLocal} n=${id}`}</Text>
        </View>
      );
    }}
  />
));
"#;

#[test]
fn updating_a_render_slot_reuses_its_plain_views_and_disposes_previous_roots() {
    let (_engine, rx) = crate::rust_classes::start(REUSE_APP, vec![registry()]);
    let first = until_text(&rx, "First c=0 l=99 n=1");
    assert!(
        first.iter().flat_map(|b| &b.items).any(
            |i| matches!(i, MountItem::Text { text, .. } if text.text == "First c=0 l=99 n=1")
        )
    );

    // Render #2 arms prop tracking (so it creates tracked views and deletes
    // the untracked Render #1 views) after running Render #1's cleanup.
    let second = until_text(&rx, "Second c=1 l=0 n=2");
    assert!(
        second.iter().flat_map(|b| &b.items).any(
            |i| matches!(i, MountItem::Text { text, .. } if text.text == "Second c=1 l=0 n=2")
        ),
        "second render should run after first cleanup with fresh signal state"
    );

    // Render #3 recycles Render #2's tracked plain views with 0 Create/Delete.
    let third = until_text(&rx, "Third c=2 l=0 n=3");
    let items: Vec<_> = third.iter().flat_map(|b| &b.items).collect();
    assert!(
        items
            .iter()
            .any(|i| matches!(i, MountItem::Text { text, .. } if text.text == "Third c=2 l=0 n=3")),
        "third render should run after second cleanup with fresh signal state: {items:?}"
    );
    if crate::vm::nshs() {
        // nshs keeps no views to use again: the new one takes the old one's
        // place, which goes.
        let gone = (items.iter()).filter(|i| matches!(i, MountItem::Remove { .. }));
        assert_eq!(gone.count(), 1, "the view before goes: {items:?}");
        return;
    }
    assert!(
        !items.iter().any(|i| matches!(i, MountItem::Create { .. })),
        "re-rendering a tracked key of the same shape must not create views: {items:?}"
    );
    assert!(
        !items.iter().any(|i| matches!(i, MountItem::Delete { .. })),
        "re-rendering a tracked key of the same shape must not delete views: {items:?}"
    );
}

/// Hands over the batches and the errors reported.
struct ReportingSink(Sender<MountBatch>, Sender<String>);

impl MountSink for ReportingSink {
    fn submit(&self, batch: MountBatch) {
        let _ = self.0.send(batch);
    }

    fn report_error(&self, message: &str) {
        let _ = self.1.send(message.to_owned());
    }
}

/// What an app shows, folded from its batches.
#[derive(Default)]
struct Shown {
    texts: HashMap<u32, String>,
    parents: HashMap<u32, u32>,
    /// The top and height of each view in its parent.
    frames: HashMap<u32, (f32, f32)>,
}

impl Shown {
    fn apply(&mut self, batch: &MountBatch) {
        for item in &batch.items {
            match item {
                MountItem::Text { id, text, .. } => {
                    self.texts.insert(*id, text.text.clone());
                }
                MountItem::Insert { parent, child, .. } => {
                    self.parents.insert(*child, *parent);
                }
                MountItem::Remove { id } => {
                    self.parents.remove(id);
                }
                MountItem::Delete { id } => {
                    self.texts.remove(id);
                    self.parents.remove(id);
                }
                MountItem::Frame { id, frame } => {
                    self.frames
                        .insert(*id, (frame.origin.y.0, frame.size.height.0));
                }
                _ => {}
            }
        }
    }

    /// Where `text` is in the window, if it is in the tree.
    fn top(&self, text: &str) -> Option<f32> {
        self.texts
            .iter()
            .filter(|(_, t)| *t == text)
            .find_map(|(id, _)| {
                let (mut id, mut top) = (*id, 0.0);
                while id != nsh_core::ROOT_ID {
                    top += self.frames.get(&id)?.0;
                    id = *self.parents.get(&id)?;
                }
                Some(top)
            })
    }

    /// The tops of rows `a`, `b` and `c`.
    fn rows(&self) -> [Option<f32>; 3] {
        ["row a", "row b", "row c"].map(|row| self.top(row))
    }
}

/// An app of [`Cards`] showing `cards`, whose `b` turns from `boom` into
/// `Banana` when `fix` runs, 600 ms after the start. `Draw` throws for a
/// label of `boom`.
fn cards_app(cards: &str) -> String {
    r#"import { ErrorBoundary, mount, signal, Text, View } from "nsh";
import { Cards } from "test/renders";

const items = signal(["a:Apple", "b:boom", "c:Cherry"]);
setTimeout(() => items.set(["a:Apple", "b:Banana", "c:Cherry"]), 600);
function Draw(props: { label: string }) {
  if (props.label === "boom") throw new Error("cannot draw");
  return <Text>{props.label}</Text>;
}

mount(() => CARDS);
"#
    .replace("CARDS", cards)
}

/// Runs [`cards_app`]: what it shows before the fix, what it shows at the
/// end, the tops of the rows after every batch and the errors reported.
fn run_cards(cards: &str) -> (Shown, Shown, Vec<[Option<f32>; 3]>, Vec<String>) {
    let (tx, rx) = crossbeam_channel::unbounded();
    let (errors_tx, errors) = crossbeam_channel::unbounded();
    let _engine = crate::rust_classes::start_to(
        &cards_app(cards),
        vec![registry()],
        None,
        ReportingSink(tx, errors_tx),
    );
    crate::wait_until(|| !rx.is_empty());
    let mut tops = Vec::new();
    let mut settle = |quiet: u64, shown: &mut Shown| {
        while let Ok(batch) = rx.recv_timeout(Duration::from_millis(quiet)) {
            shown.apply(&batch);
            tops.push(shown.rows());
        }
    };
    let mut before = Shown::default();
    settle(300, &mut before);
    let mut after = Shown {
        texts: before.texts.clone(),
        parents: before.parents.clone(),
        frames: before.frames.clone(),
    };
    settle(900, &mut after);
    (before, after, tops, errors.try_iter().collect())
}

/// The height of a line of [`Draw`](cards_app)'s text.
const LINE: f32 = 17.0;

/// `cards` renders `b` with a function that throws, outside any error
/// boundary: the error is reported, the row is as high as the rest of it and
/// the rows after it follow it; its next value draws it.
fn a_failed_row_is_measured_and_recovers(cards: &str) {
    let (before, after, _, errors) = run_cards(cards);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("cannot draw"), "{errors:?}");
    let c = 80.0 + LINE + 80.0;
    assert_eq!(before.rows(), [Some(0.0), Some(80.0 + LINE), Some(c)]);
    assert!(before.top("Cherry").is_some());

    assert_eq!(after.top("Banana"), Some(80.0 + LINE + 80.0));
    assert_eq!(after.rows(), [Some(0.0), Some(80.0 + LINE), Some(c + LINE)]);
}

#[test]
fn a_row_whose_render_function_throws_is_measured_without_it() {
    a_failed_row_is_measured_and_recovers(
        "<Cards items={items()} renderItem={(label) => <Draw label={label} />} />",
    );
}

/// The same for a function the component holds itself, which is called once
/// per key and then follows its props.
#[test]
fn a_row_whose_component_function_throws_is_measured_without_it() {
    a_failed_row_is_measured_and_recovers("<Cards items={items()} card={Draw} />");
}

/// A list still waits for what the app draws: no row is ever placed after
/// one measured without its content.
#[test]
fn a_row_is_not_measured_before_the_app_drew_it() {
    let (before, _, tops, errors) =
        run_cards("<Cards items={items()} renderItem={(label) => <Text>{label}</Text>} />");
    assert_eq!(errors, [""; 0]);
    let drawn = 80.0 + LINE;
    assert_eq!(before.rows(), [Some(0.0), Some(drawn), Some(2.0 * drawn)]);
    assert!(
        tops.iter().all(|rows| rows[1] != Some(80.0)),
        "a row measured empty: {tops:?}"
    );
}

/// An error boundary in what the app draws shows its fallback in the row.
#[test]
fn an_error_boundary_in_a_row_shows_its_fallback_there() {
    let (before, _, _, errors) = run_cards(
        r#"<Cards items={items()} renderItem={(label) => (
  <ErrorBoundary fallback={<Text>caught</Text>}><Draw label={label} /></ErrorBoundary>
)} />"#,
    );
    assert_eq!(errors, [""; 0]);
    let drawn = 80.0 + LINE;
    assert_eq!(before.top("caught"), Some(drawn + 80.0));
    assert_eq!(before.rows(), [Some(0.0), Some(drawn), Some(2.0 * drawn)]);
}

/// One around the component shows its fallback in the component's place: the
/// error is the boundary's, not reported.
#[test]
fn an_error_boundary_around_the_component_replaces_it() {
    let (before, after, _, errors) = run_cards(
        r#"(
  <ErrorBoundary fallback={<Text>caught</Text>}>
    <Cards items={items()} renderItem={(label) => <Draw label={label} />} />
  </ErrorBoundary>
)"#,
    );
    assert!(
        errors.iter().all(|e| !e.contains("cannot draw")),
        "{errors:?}"
    );
    for shown in [before, after] {
        assert_eq!(shown.top("caught"), Some(0.0));
        assert_eq!(shown.rows(), [None; 3]);
    }
}

/// A row that already rendered plain content and then throws on a later
/// update (both on Render #2 arming and Render #3+ recycling) leaves its
/// holder in the host, empty, is re-measured without the old content, and
/// starts a fresh pass on the next value.
#[test]
fn a_row_whose_later_render_throws_empties_its_holder_and_recovers() {
    let app = r#"import { mount, signal, Text } from "nsh";
import { Cards } from "test/renders";

const items = signal(["a:Apple", "b:B1", "c:Cherry"]);
setTimeout(() => items.set(["a:Apple", "b:B2", "c:Cherry"]), 200);
setTimeout(() => items.set(["a:Apple", "b:B3", "c:Cherry"]), 400);
setTimeout(() => items.set(["a:Apple", "b:boom", "c:Cherry"]), 600);
setTimeout(() => items.set(["a:Apple", "b:Banana", "c:Cherry"]), 1100);

function Draw(props: { label: string }) {
  if (props.label === "boom") throw new Error("cannot draw");
  return <Text>{props.label}</Text>;
}

mount(() => <Cards items={items()} renderItem={(label) => <Draw label={label} />} />);
"#;
    let (tx, rx) = crossbeam_channel::unbounded();
    let (errors_tx, errors) = crossbeam_channel::unbounded();
    let _engine =
        crate::rust_classes::start_to(app, vec![registry()], None, ReportingSink(tx, errors_tx));
    crate::wait_until(|| !rx.is_empty());

    let mut shown = Shown::default();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut saw_thrown_layout = false;
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(batch) => {
                shown.apply(&batch);
                let c_empty = 80.0 + LINE + 80.0;
                if shown.top("B3").is_none()
                    && shown.top("B2").is_none()
                    && shown.top("B1").is_none()
                    && shown.top("Banana").is_none()
                    && shown.rows() == [Some(0.0), Some(80.0 + LINE), Some(c_empty)]
                {
                    saw_thrown_layout = true;
                }
                if shown.top("Banana").is_some() {
                    break;
                }
            }
            Err(_) if shown.top("Banana").is_some() => break,
            Err(_) => {}
        }
    }
    let reported: Vec<String> = errors.try_iter().collect();
    assert_eq!(reported.len(), 1, "{reported:?}");
    assert!(reported[0].contains("cannot draw"), "{reported:?}");
    assert!(
        saw_thrown_layout,
        "expected row b to collapse to empty holder height after throw"
    );
    let c_drawn = 80.0 + LINE + 80.0 + LINE;
    assert_eq!(shown.top("Banana"), Some(80.0 + LINE + 80.0));
    assert_eq!(shown.rows(), [Some(0.0), Some(80.0 + LINE), Some(c_drawn)]);
}
