//! A Rust view's input follows its bound `value`: an edit whose handler
//! leaves the value as it was goes back to it, as does one the source is
//! written the same value for later; an edit no one writes for stays. The
//! source may be a prop JS gives the view's component.

use std::cell::{Cell, RefCell};

use serde_json::json;

use super::*;
use crate::{
    Prop,
    element::{Children, Props, Root},
    prelude::*,
};

thread_local! {
    /// What the mounted field's text comes from, written as a timer or a
    /// response writes it: with no edit to answer.
    static SOURCE: Cell<Option<Signal<String>>> = const { Cell::new(None) };
    /// What ran because the source changed.
    static RUNS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The signal a field's text comes from.
fn source() -> Signal<String> {
    let text = signal(String::new());
    SOURCE.with(|s| s.set(Some(text)));
    text
}

fn only_digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// A mounted component, and the edits the user made in its first input.
struct Field {
    core: Core<FakeEngine>,
    inputs: Vec<NodeId>,
    input: NodeId,
    count: u32,
}

impl Field {
    fn of<C: Component>() -> Self
    where
        C::Props: Default,
    {
        let mut core = core();
        core.mount_root(&Root::of::<C>());
        Self::shown(core)
    }

    /// `C` placed by JS as node 2, given `props` and, when `listened`, a
    /// handler of its events.
    fn placed<C: Component>(props: &[(&'static str, &str)], listened: bool) -> Self {
        let mut core = core();
        let mut registry = crate::element::Registry::new();
        registry.register::<C>();
        core.set_components(registry);
        let (id, tag) = (2, Tag::View);
        let component = Prop::Component(std::any::type_name::<C>().into());
        let mut ops = vec![
            Op::Create { id, tag },
            Op::SetProp {
                id,
                prop: component,
            },
            Op::SetListened {
                host: id,
                events: u16::from(listened),
            },
        ];
        ops.extend(props.iter().map(|(name, value)| given::<C>(name, value)));
        ops.push(Op::Insert {
            parent: ROOT_ID,
            child: id,
            before: None,
        });
        apply(&mut core, ops);
        Self::shown(core)
    }

    fn shown(mut core: Core<FakeEngine>) -> Self {
        let batch = core.commit().unwrap();
        let inputs: Vec<_> = batch
            .items
            .iter()
            .filter_map(|i| match i {
                MountItem::Create {
                    id,
                    kind: ViewKind::Input,
                } => Some(*id),
                _ => None,
            })
            .collect();
        // The platform takes the values its inputs are made with.
        let count = batch.items.iter().find_map(|i| match i {
            MountItem::InputValue { id, count, .. } if *id == inputs[0] => Some(*count),
            _ => None,
        });
        let count = count.unwrap_or_default();
        Self {
            core,
            input: inputs[0],
            inputs,
            count,
        }
    }

    /// The input shows `text` after an edit of the user's, which the engine
    /// hears of.
    fn hear(&mut self, text: &str) {
        self.count += 1;
        let payload = EventPayload::Text {
            text: text.into(),
            count: self.count,
        };
        self.core.input_changed(self.input, text, self.count);
        self.core
            .component_event(self.input, EventKind::ChangeText, &payload);
    }

    /// The text the input is told to show after what the app did, if any: as
    /// of the last edit, or a platform would drop it.
    fn told(&mut self) -> Option<String> {
        let batch = self.core.commit()?;
        batch.items.iter().find_map(|i| match i {
            MountItem::InputValue { id, text, count } => {
                let edits = *count & crate::input_count::EDITS;
                let held = self.count & crate::input_count::EDITS;
                assert_eq!((*id, edits), (self.input, held));
                self.count = *count;
                Some(text.clone())
            }
            _ => None,
        })
    }

    /// The user makes its text `text`; what it is told to show instead.
    fn edit(&mut self, text: &str) -> Option<String> {
        self.hear(text);
        self.told()
    }

    /// JS gives component `C`, on node 2, `value` as its prop `name`: a
    /// text it had, too.
    fn give<C: Component>(&mut self, name: &'static str, value: &str) {
        self.core.apply(given::<C>(name, value)).unwrap();
    }

    /// What JS hears of since the last call.
    fn heard(&mut self) -> Vec<String> {
        let mut events = Vec::new();
        self.core.take_events(&mut events);
        events.iter().map(|e| format!("{e:?}")).collect()
    }

    /// The app writes the source `text`, outside any event of the input.
    fn write(&self, text: &str) {
        let source = SOURCE.with(Cell::get).unwrap();
        let _entered = self.core.components.runtime.enter();
        source.set(text.into());
    }
}

/// The op that gives `C`, on node 2, `value` as its prop `name`.
fn given<C: Component>(name: &'static str, value: &str) -> Op {
    Op::SetProp {
        id: 2,
        prop: rust_prop::<C::Props>(name, Some(json!(value))),
    }
}

/// Keeps the digits of an edit; says what it holds in a text.
#[component]
fn Digits() -> impl IntoElement {
    let code = source();
    view()
        .child(
            input()
                .value(move || code.get())
                .on_change(move |text: &str| code.set(only_digits(text))),
        )
        .child(text(move || {
            let code = code.get();
            RUNS.with(|r| r.borrow_mut().push(code.clone()));
            code
        }))
}

#[test]
fn an_edit_its_handler_leaves_the_value_for_goes_back_to_it() {
    let mut field = Field::of::<Digits>();
    RUNS.with(|r| r.borrow_mut().clear());
    assert_eq!(field.edit("1"), None, "it shows what was accepted");
    assert_eq!(field.edit("12"), None);
    assert_eq!(field.edit("12a").as_deref(), Some("12"));
    // Again, from what it was told to show.
    assert_eq!(field.edit("b12").as_deref(), Some("12"));
    assert_eq!(field.edit("123"), None);
    // The value did not change, so what else reads it does not run.
    let runs = RUNS.with(|r| r.borrow().clone());
    assert_eq!(runs, ["1", "12", "123"]);
}

/// Keeps the first three characters of an edit, in place.
#[component]
fn Three() -> impl IntoElement {
    let name = signal(String::new());
    input()
        .value(move || name.get())
        .on_change(move |text: &str| {
            name.update(|name| {
                text.clone_into(name);
                name.truncate(3);
            })
        })
}

/// [`Three`], whose view is another component's: one node for both.
#[component]
fn AroundThree() -> impl IntoElement {
    three()
}

#[test]
fn a_text_cut_to_its_limit_shows_the_limit() {
    let mut field = Field::of::<Three>();
    assert_eq!(field.edit("abc"), None);
    assert_eq!(field.edit("abcd").as_deref(), Some("abc"));
    let mut field = Field::of::<AroundThree>();
    assert_eq!(field.edit("abc"), None);
    assert_eq!(field.edit("abcd").as_deref(), Some("abc"));
}

/// Takes no edit itself.
#[component]
fn Silent() -> impl IntoElement {
    let text = source();
    input().value(move || text.get())
}

#[test]
fn an_edit_stays_until_the_source_is_written() {
    let mut field = Field::of::<Silent>();
    assert_eq!(field.edit("ab"), None, "no one wrote the source");
    // Late, as after a check: the same value.
    field.write("");
    assert_eq!(field.told().as_deref(), Some(""));
    field.write("");
    assert_eq!(field.told(), None, "it shows the value already");
}

#[test]
fn a_write_for_one_edit_leaves_the_next_as_typed() {
    let mut field = Field::of::<Silent>();
    // Typed on before the write for the first edit was passed on.
    field.hear("a");
    field.write("");
    field.hear("ab");
    assert_eq!(field.told(), None, "nothing was written since");
    field.write("");
    assert_eq!(field.told().as_deref(), Some(""));
    // Each edit answered: once, as of the last.
    let mut field = Field::of::<Digits>();
    field.edit("1");
    field.hear("1a");
    field.hear("1ab");
    assert_eq!(field.told().as_deref(), Some("1"));
}

/// Shows what it keeps with a sign before it: the digits of an edit.
#[component]
fn Signed() -> impl IntoElement {
    let code = signal(String::new());
    let signed = computed(move || format!("#{}", code.get()));
    input()
        .value(move || signed.get())
        .on_change(move |text: &str| code.set(only_digits(text)))
}

/// Keeps an edit whole and shows its digits.
#[component]
fn Shown() -> impl IntoElement {
    let typed = signal(String::new());
    let digits = computed(move || only_digits(&typed.get()));
    input()
        .value(move || digits.get())
        .on_change(move |text: &str| typed.set(text.to_owned()))
}

#[test]
fn a_value_through_a_memo_follows_what_the_memo_reads() {
    // The signal is written what it held.
    let mut field = Field::of::<Signed>();
    assert_eq!(field.edit("#1"), None);
    assert_eq!(field.edit("#1a").as_deref(), Some("#1"));
    // The signal changes, and the memo gives what it gave.
    let mut field = Field::of::<Shown>();
    assert_eq!(field.edit("1"), None);
    assert_eq!(field.edit("1a").as_deref(), Some("1"));
}

/// What a form keeps of a field: its text and how often it was edited.
#[derive(Clone, PartialEq)]
struct Entry {
    text: String,
    edits: u32,
}

#[component]
fn Counted() -> impl IntoElement {
    let entry = signal(Entry {
        text: String::new(),
        edits: 0,
    });
    view()
        .child(
            input()
                .value(move || entry.with(|e| e.text.clone()))
                .on_change(move |text: &str| {
                    entry.set(Entry {
                        text: only_digits(text),
                        edits: entry.get_untracked().edits + 1,
                    })
                }),
        )
        .child(text(move || format!("{} edits", entry.get().edits)))
}

#[test]
fn a_new_object_with_the_same_text_puts_it_back() {
    let mut field = Field::of::<Counted>();
    assert_eq!(field.edit("1"), None);
    assert_eq!(field.edit("1a").as_deref(), Some("1"));
}

/// Writes something else, then what it held, in one handler.
#[component]
fn Undone() -> impl IntoElement {
    let text = signal(String::from("ab"));
    input()
        .value(move || text.get())
        .on_change(move |typed: &str| {
            text.set(typed.to_owned());
            text.set("ab".into());
        })
}

#[test]
fn a_value_written_away_and_back_puts_it_back() {
    let mut field = Field::of::<Undone>();
    assert_eq!(field.edit("abc").as_deref(), Some("ab"));
}

/// A labeled input a parent controls.
#[derive(Clone, PartialEq, Props)]
struct LabeledProps {
    value: crate::element::Prop<String>,
    #[prop(default)]
    hint: crate::element::Prop<String>,
}

#[derive(Event)]
enum LabeledEvent {
    Change(String),
}

#[component]
fn Labeled(props: LabeledProps, cx: Scope<LabeledEvent>) -> impl IntoElement {
    view().child(text("Code")).child(
        input()
            .value(props.value)
            .placeholder(props.hint)
            .on_change(move |text: &str| cx.emit(LabeledEvent::Change(text.to_owned()))),
    )
}

#[component]
fn LabeledDigits() -> impl IntoElement {
    let code = signal(String::new());
    labeled()
        .value(move || code.get())
        .on_change(move |text: &String| code.set(only_digits(text)))
}

#[test]
fn a_value_given_a_component_follows_its_parents_signal() {
    let mut field = Field::of::<LabeledDigits>();
    assert_eq!(field.edit("1"), None);
    assert_eq!(field.edit("1a").as_deref(), Some("1"));
}

/// [`Labeled`] in a component of its own, which hands on what it is given.
#[component]
fn Nested(props: LabeledProps, cx: Scope<LabeledEvent>) -> impl IntoElement {
    view().child(
        labeled()
            .value(move || props.value.get())
            .hint(props.hint)
            .on_change(move |text: &String| cx.emit(LabeledEvent::Change(text.clone()))),
    )
}

#[test]
fn a_value_js_gives_a_component_again_puts_it_back() {
    fn check<C: Component>() {
        let mut field = Field::placed::<C>(&[("value", "12"), ("hint", "Code")], true);
        // JS judges the app's answer against the edit, so it hears of that
        // first.
        field.hear("12a");
        assert_eq!(field.heard(), ["Typed(2)", "Component(2, change)"]);
        assert_eq!(field.told(), None, "it was given nothing since");
        field.give::<C>("hint", "Code");
        assert_eq!(field.told(), None, "the text does not read the hint");
        field.give::<C>("hint", "Number");
        assert_eq!(field.told(), None);
        field.give::<C>("value", "12");
        assert_eq!(field.told().as_deref(), Some("12"));
        field.give::<C>("value", "12");
        assert_eq!(field.told(), None, "it shows the value already");
    }
    check::<Labeled>();
    check::<Nested>();
}

#[test]
fn js_hears_of_an_edit_only_from_a_component_it_gives_props_and_listens_to() {
    // Its own event is sent all the same: JS drops it.
    let mut field = Field::placed::<Nested>(&[("value", "12")], false);
    field.hear("12a");
    assert_eq!(field.heard(), ["Component(2, change)"]);
    // The field in it is given its text by Rust.
    let mut field = Field::placed::<LabeledDigits>(&[], true);
    field.hear("a");
    assert!(field.heard().is_empty(), "it gives nothing");
    assert_eq!(field.told().as_deref(), Some(""));
}

/// Holds its content.
#[derive(Clone, PartialEq, Props)]
struct FrameProps {
    children: Children,
}

#[component]
fn Frame(props: FrameProps) -> impl IntoElement {
    view().p_2().child(props.children)
}

#[component]
fn Framed() -> impl IntoElement {
    let code = signal(String::new());
    frame().child(
        input()
            .value(move || code.get())
            .on_change(move |text: &str| code.set(only_digits(text))),
    )
}

#[test]
fn an_input_in_another_components_content_goes_back_to_its_value() {
    let mut field = Field::of::<Framed>();
    assert_eq!(field.edit("1"), None);
    assert_eq!(field.edit("1a").as_deref(), Some("1"));
}

/// Two inputs of one signal, which takes digits.
#[component]
fn Twins() -> impl IntoElement {
    let code = signal(String::new());
    let field = move || {
        input()
            .value(move || code.get())
            .on_change(move |text: &str| code.set(only_digits(text)))
    };
    view().child(field()).child(field())
}

#[test]
fn of_two_inputs_of_one_signal_the_one_typed_into_goes_back() {
    // `told` checks that no other input is told anything.
    let mut field = Field::of::<Twins>();
    assert_eq!(field.edit("a").as_deref(), Some(""));
}

/// Keeps its text empty, and goes once `x` is typed.
#[component]
fn Closing() -> impl IntoElement {
    let text = source();
    let open = signal(true);
    view().child(when(
        move || open.get(),
        move || {
            input()
                .value(move || text.get())
                .on_change(move |typed: &str| {
                    open.set(typed != "x");
                    text.set(String::new());
                })
        },
    ))
}

#[test]
fn an_input_its_handler_takes_out_is_told_nothing() {
    let mut field = Field::of::<Closing>();
    assert_eq!(field.edit("a").as_deref(), Some(""));
    assert_eq!(field.edit("x"), None);
    assert!(field.core.key(field.input).is_err(), "it is gone");
    field.write("");
    assert_eq!(field.told(), None);
}

/// An input that keeps its own text beside one that is bound; each writes
/// the bound one's text.
#[component]
fn Mixed() -> impl IntoElement {
    let bound = signal(String::new());
    let write = move |_: &str| bound.set(String::new());
    view()
        .child(input().value(move || bound.get()).on_change(write))
        .child(input().default_value("a").on_change(write))
}

#[test]
fn an_input_without_a_value_keeps_its_own_text() {
    let mut field = Field::of::<Mixed>();
    assert_eq!(field.edit("b").as_deref(), Some(""));
    (field.input, field.count) = (field.inputs[1], 0);
    assert_eq!(field.edit("ab"), None);
}

/// Keeps an edit whole.
#[component]
fn Kept() -> impl IntoElement {
    let text = source();
    input()
        .value(move || text.get())
        .on_change(move |value: &str| text.set(value.to_owned()))
}

/// The app and the platform apart: an input of node 2, and what its platform
/// holds until a value reaches it.
struct Apart {
    core: Core<FakeEngine>,
    count: u32,
}

/// What the app hears of an input's text event; `None`: what was reported.
fn told_text(
    c: &mut Core<FakeEngine>,
    id: NodeId,
    kind: EventKind,
    (text, count): (&str, u32),
) -> Option<String> {
    let reported = text.to_owned();
    let mut payload = EventPayload::Text {
        text: reported,
        count,
    };
    c.event_target(id, kind, &mut payload);
    match payload {
        EventPayload::Text { text: heard, .. } => (heard != text).then_some(heard),
        _ => unreachable!(),
    }
}

/// An edit, as the engine hands it on.
fn heard(c: &mut Core<FakeEngine>, id: NodeId, text: &str, count: u32) -> Option<String> {
    c.input_changed(id, text, count);
    told_text(c, id, EventKind::ChangeText, (text, count))
}

fn returned(c: &mut Core<FakeEngine>, text: &str, count: u32) -> Option<String> {
    told_text(c, 2, EventKind::SubmitEditing, (text, count))
}

/// The app hears that an input method composes, or stopped.
fn told(c: &mut Core<FakeEngine>, composing: bool) {
    let map = vec![("composing", PayloadValue::Bool(composing))];
    c.event_target(2, EventKind::CompositionChange, &mut EventPayload::Map(map));
}

impl Apart {
    fn new() -> Self {
        let mut core = core();
        let (id, tag) = (2, Tag::Input);
        let prop = Prop::Value(String::new());
        let mut ops = vec![Op::Create { id, tag }, Op::SetProp { id, prop }];
        ops.push(Op::Insert {
            parent: ROOT_ID,
            child: id,
            before: None,
        });
        apply(&mut core, ops);
        core.commit();
        Self { core, count: 0 }
    }

    fn listen(&mut self, enabled: bool) {
        let event = EventKind::CompositionChange;
        let id = 2;
        self.core.apply(Op::Listen { id, event, enabled }).unwrap();
    }

    /// An input method composes, and the app listens.
    fn composes(&mut self) {
        self.listen(true);
        told(&mut self.core, true);
    }

    /// The user's edit leaves `text` in the platform; what the app hears.
    fn edit(&mut self, text: &str) -> String {
        self.count += 1;
        let moved = heard(&mut self.core, 2, text, self.count);
        moved.unwrap_or_else(|| text.to_owned())
    }

    /// The app sets `text`; the value sent, if any.
    fn set(&mut self, text: &str) -> Option<(String, u32)> {
        let prop = Prop::Value(text.into());
        self.core.apply(Op::SetProp { id: 2, prop }).unwrap();
        self.sent()
    }

    fn sent(&mut self) -> Option<(String, u32)> {
        let batch = self.core.commit()?;
        batch.items.iter().find_map(|i| match i {
            MountItem::InputValue { text, count, .. } => Some((text.clone(), *count)),
            _ => None,
        })
    }

    /// The platform takes the value sent with `count`.
    fn take(&mut self, count: u32) {
        assert!(!crate::input_count::is_stale(count, self.count));
        self.count = count;
    }
}

#[test]
fn a_key_typed_before_the_input_was_emptied_stays_alone() {
    let mut app = Apart::new();
    app.edit("one");
    let (_, stale) = app.set("").unwrap();
    assert_eq!(app.edit("onet"), "t");
    assert!(crate::input_count::is_stale(stale, app.count));
    // Typed on before the text sent again arrived.
    assert_eq!(app.sent().unwrap().0, "t");
    assert_eq!(app.edit("onetw"), "tw");
    let (text, count) = app.sent().unwrap();
    assert_eq!(text, "tw");
    app.take(count);
    assert_eq!(app.edit("two"), "two");
    assert_eq!(app.sent(), None);
}

#[test]
fn a_text_typed_over_the_one_just_sent_is_kept_whole() {
    // Selected as Return sent it: what is left reads as a deletion, too.
    for (sent, first, next) in [
        ("hello", "h", "he"),
        ("hello", "o", "ok"),
        ("hello", "w", "wo"),
        ("hi", "h", "he"),
        ("a", "a", "ap"),
        ("hello", "help", "help!"),
        ("hello", "hello", "hello!"),
        ("👍🏽 yes", "👍🏽", "👍🏽!"),
    ] {
        let mut app = Apart::new();
        app.edit(sent);
        app.set("").unwrap();
        assert_eq!(app.edit(first), first, "over {sent}");
        assert_eq!(app.edit(next), next, "over {sent}");
    }
    // Deletions of the text sent, and of what was typed since.
    for (edits, left) in [
        (&["hell"][..], ""),
        (&["he"], ""),
        (&["hellot", "hellotw", "hellot"], "t"),
        (&["hellot", "hello"], ""),
        (&["hellot", "helloteh", "hellothe "], "the "),
        // What was typed since begins as the text sent.
        (&["helloh", "hello"], ""),
        (&["helloh", "hellohe", "hello喝"], "喝"),
        (&["helloh", "helloh"], "h"),
    ] {
        let mut app = Apart::new();
        app.edit("hello");
        app.set("").unwrap();
        let heard = edits.iter().map(|text| app.edit(text)).last();
        assert_eq!(heard.as_deref(), Some(left), "{edits:?}");
    }
    // Before the part the app replaced.
    let mut app = Apart::new();
    app.edit("teh cat :sm");
    app.set("teh cat 😄").unwrap();
    assert_eq!(app.edit("the cat :sm"), "the cat 😄");
}

#[test]
fn the_text_just_sent_typed_again_is_kept_whole() {
    let mut app = Apart::new();
    app.edit("one");
    let (_, count) = app.set("").unwrap();
    app.take(count);
    assert_eq!(app.edit("onet"), "onet", "pasted into the emptied input");
    assert_eq!(app.sent(), None);
    // A value the input shows already is taken too.
    let (_, count) = app.set("").unwrap();
    app.take(count);
    assert_eq!(app.set("a").unwrap().0, "a");
}

#[test]
fn an_edit_goes_where_it_was_made_in_the_apps_text() {
    // The app's text, what the user made of "hello", and what comes of both.
    for (set, edited, both) in [
        ("hello[ab]", "hellox", "hello[ab]x"),
        ("hello[ab]", "hexllo", "hexllo[ab]"),
        ("hello[ab]", "hell", "hell[ab]"),
        ("hello[ab]", "all new", "all new[ab]"),
        ("say hello", "hello!", "say hello!"),
        ("say hello", "ello", "say ello"),
        ("Dear Ada,", "hellox", "Dear Ada,x"),
        ("Dear Ada,", "all new", "all new"),
        ("", "hell", ""),
        ("", "xhello", "x"),
        ("\u{1f600}", "hello\u{1f601}", "\u{1f600}\u{1f601}"),
    ] {
        let mut app = Apart::new();
        app.edit("hello");
        app.set(set).unwrap();
        assert_eq!(app.edit(edited), both, "{set:?} {edited:?}");
        assert_eq!(
            app.sent().map(|s| s.0).as_deref(),
            (both != edited).then_some(both)
        );
    }
}

#[test]
fn an_edit_moved_keeps_to_the_max_length() {
    // The app's text, what the user made of "hi", and what comes of both.
    for (set, edited, both) in [
        ("hello", "hix", "hello"),
        ("hell", "hixyz", "hellx"),
        ("longer than that", "hix", "longer than that"),
        ("hello!", "i", "ello!"),
        ("", "hixyz", "xyz"),
    ] {
        let mut app = Apart::new();
        let prop = Prop::MaxLength(Some(5));
        app.core.apply(Op::SetProp { id: 2, prop }).unwrap();
        app.edit("hi");
        app.set(set).unwrap();
        assert_eq!(app.edit(edited), both, "{set:?} {edited:?}");
    }
}

#[test]
fn a_late_echo_takes_no_key_back() {
    let mut app = Apart::new();
    app.edit("a");
    app.edit("ab");
    app.set("a").unwrap();
    assert_eq!(app.edit("abc"), "abc");
    assert_eq!(app.sent(), None);
}

#[test]
fn late_echoes_one_after_another_take_no_key_back() {
    let mut app = Apart::new();
    for text in ["a", "ab", "abc"] {
        app.edit(text);
    }
    app.set("a").unwrap();
    app.set("ab").unwrap();
    assert_eq!(app.edit("abcd"), "abcd");
    // Nor do values set one after another as the user composes.
    let mut app = Apart::new();
    app.edit("ab");
    app.core.input_composing(2, Some("abn"));
    app.set("x").unwrap();
    app.set("y").unwrap();
    assert_eq!(app.edit("ab\u{4f60}"), "ab\u{4f60}");
}

#[test]
fn a_key_typed_before_a_text_sent_back_and_the_empty_value_goes_alone() {
    let mut app = Apart::new();
    app.edit("a");
    app.edit("ab");
    // An echo the next key comes before: the text goes back as typed.
    let prop = Prop::Value("a".into());
    app.core.apply(Op::SetProp { id: 2, prop }).unwrap();
    assert_eq!(app.edit("abc"), "abc");
    app.sent().unwrap();
    app.set("").unwrap();
    assert_eq!(app.edit("abcd"), "d");
}

#[test]
fn a_late_echo_of_a_text_the_app_heard_of_takes_no_key_back() {
    // The app heard "t" for the platform's "onet".
    let mut app = Apart::new();
    app.edit("one");
    app.set("").unwrap();
    assert_eq!(app.edit("onet"), "t");
    let (_, count) = app.sent().unwrap();
    app.take(count);
    assert_eq!(app.edit("tw"), "tw");
    app.set("t").unwrap();
    assert_eq!(app.edit("two"), "two");
    assert_eq!(app.sent(), None);
}

#[test]
fn a_late_echo_brings_nothing_sent_back() {
    // The platform has not taken the moved text when the echo comes.
    let mut app = Apart::new();
    app.edit("one");
    app.set("").unwrap();
    app.edit("onet");
    app.sent().unwrap();
    assert_eq!(app.edit("onetw"), "tw");
    app.sent().unwrap();
    app.set("t").unwrap();
    assert!(!app.edit("onetwo").contains("one"));
}

#[test]
fn a_key_typed_before_an_echo_and_the_empty_value_goes_alone() {
    let mut app = Apart::new();
    app.edit("o");
    app.edit("one");
    // Sent as it was: the platform is a value behind when it is emptied.
    for text in ["o", "one"] {
        let prop = Prop::Value(text.into());
        app.core.apply(Op::SetProp { id: 2, prop }).unwrap();
    }
    assert_eq!(app.sent().unwrap().0, "one");
    app.set("").unwrap();
    assert_eq!(app.edit("onet"), "t");
}

#[test]
fn a_filtered_edit_sent_in_one_turn_goes_too() {
    // "1x" filtered to "1", an echo, then sent and emptied in one commit.
    let mut app = Apart::new();
    app.edit("1");
    app.edit("1x");
    for text in ["1", ""] {
        let prop = Prop::Value(text.into());
        app.core.apply(Op::SetProp { id: 2, prop }).unwrap();
    }
    assert_eq!(app.sent().unwrap().0, "");
    assert_eq!(app.edit("1x2"), "2");
}

#[test]
fn a_composition_begun_before_the_input_was_emptied_loses_the_old_text() {
    let mut app = Apart::new();
    app.edit("one");
    app.set("").unwrap();
    // As the platforms that keep what is composed in the text report it.
    app.core.input_composing(2, Some("onen"));
    assert_eq!(app.edit("onen"), "n");
    app.core.input_composing(2, Some("oneni"));
    assert_eq!(app.edit("oneni"), "ni");
    assert_eq!(app.edit("one\u{4f60}"), "\u{4f60}");
    app.core.input_composing(2, None);
    assert_eq!(app.sent().unwrap().0, "\u{4f60}");
}

#[test]
fn a_value_that_answers_a_composition_changes_nothing_composed() {
    let mut app = Apart::new();
    app.core.input_composing(2, Some("n"));
    app.edit("n");
    app.set("N").unwrap();
    assert_eq!(app.edit("ni"), "ni");
}

#[test]
fn a_value_that_answers_a_composition_the_app_was_told_of_is_dropped() {
    // A platform that keeps what is composed out of the text, and says so to
    // the app only.
    let mut app = Apart::new();
    app.edit("abcd");
    app.composes();
    let (_, held) = app.set("held").unwrap();
    told(&mut app.core, false);
    app.take(held);
    app.composes();
    app.set("stale").unwrap();
    assert_eq!(app.edit("held\u{597d}"), "held\u{597d}");
    told(&mut app.core, false);
    // Set once it ended, a value takes the text's place again.
    app.set("").unwrap();
    assert_eq!(app.edit("held\u{597d}t"), "t");
}

#[test]
fn a_composition_the_app_was_told_of_after_it_emptied_the_input_loses_the_old_text() {
    let mut app = Apart::new();
    app.edit("one");
    app.set("").unwrap();
    app.composes();
    assert_eq!(app.edit("one\u{4f60}"), "\u{4f60}");
}

#[test]
fn an_input_emptied_while_a_keyboard_composes_loses_the_old_text() {
    // Android composes each word typed: the app sends "one" before it ends.
    for told in [true, false] {
        let mut app = Apart::new();
        if told {
            app.composes();
        } else {
            app.core.input_composing(2, Some("one"));
        }
        app.edit("one");
        app.set("").unwrap();
        assert_eq!(app.edit("onet"), "t", "{told}");
    }
}

#[test]
fn a_composition_nobody_is_told_of_any_more_answers_nothing() {
    // `late`: it was on its way as the app stopped listening.
    for late in [false, true] {
        let mut app = Apart::new();
        app.composes();
        app.edit("one");
        app.listen(false);
        if late {
            told(&mut app.core, true);
        }
        app.set("/").unwrap();
        assert_eq!(app.edit("onet"), "/t", "{late}");
    }
}

#[test]
fn return_before_the_apps_text_arrived_submits_the_apps_text() {
    let mut app = Apart::new();
    app.edit("one");
    app.set("").unwrap();
    app.edit("onetwo");
    let submitted = returned(&mut app.core, "onetwo", app.count);
    assert_eq!(submitted.as_deref(), Some("two"));
    let (_, count) = app.sent().unwrap();
    app.take(count);
    app.edit("two!");
    assert_eq!(returned(&mut app.core, "two!", app.count), None);
}

#[test]
fn a_bound_value_hears_the_edit_on_what_the_app_wrote() {
    let mut field = Field::of::<Kept>();
    field.edit("one");
    field.write("");
    let held = field.count;
    assert_eq!(field.told().as_deref(), Some(""));
    // The key landed first: the platform did not take it.
    field.count = held + 1;
    let moved = heard(&mut field.core, field.input, "onet", field.count);
    let (text, count) = (moved.unwrap(), field.count);
    let payload = EventPayload::Text { text, count };
    field
        .core
        .component_event(field.input, EventKind::ChangeText, &payload);
    assert_eq!(field.told().as_deref(), Some("t"));
}

#[test]
fn a_draft_typed_and_sent_in_one_turn_goes_too() {
    // Its binding gives every text of the turn, echoes first, the empty one
    // last: only that is sent.
    let mut field = Field::of::<Kept>();
    for (text, count) in [("o", 1), ("on", 2), ("one", 3)] {
        assert_eq!(heard(&mut field.core, field.input, text, count), None);
        let text = text.to_owned();
        let payload = EventPayload::Text { text, count };
        field
            .core
            .component_event(field.input, EventKind::ChangeText, &payload);
    }
    field.count = 3;
    field.write("");
    let held = field.count;
    assert_eq!(field.told().as_deref(), Some(""));
    // The key landed before that value.
    let moved = heard(&mut field.core, field.input, "onet", held + 1);
    assert_eq!(moved.as_deref(), Some("t"));
}

#[test]
fn values_set_one_after_another_are_told_apart() {
    // The input took the first and not the second when the key landed.
    let mut app = Apart::new();
    app.edit("one");
    let (_, first) = app.set("two").unwrap();
    app.set("three").unwrap();
    app.take(first);
    assert_eq!(app.edit("two!"), "three!");
    assert_eq!(app.sent().unwrap().0, "three!");
    // Longer ago than is kept: the edit stays as typed.
    let mut app = Apart::new();
    app.edit("one");
    for text in ["1", "2", "3", "4", "5"] {
        app.set(text).unwrap();
    }
    assert_eq!(app.edit("onet"), "onet");
}

#[test]
fn a_read_only_input_keeps_no_text_it_showed() {
    let mut app = Apart::new();
    let prop = Prop::Readonly(true);
    app.core.apply(Op::SetProp { id: 2, prop }).unwrap();
    app.set("log").unwrap();
    app.set("log, more").unwrap();
    let key = app.core.key(2).unwrap();
    let input = app.core.nodes[key as usize].input.as_ref().unwrap();
    assert!(input.typed.is_none());
}

#[test]
fn a_field_that_hides_its_caret_reports_what_the_platform_holds() {
    let mut app = Apart::new();
    let prop = Prop::Caret(false);
    app.core.apply(Op::SetProp { id: 2, prop }).unwrap();
    app.edit("one");
    app.set("").unwrap();
    assert_eq!(app.edit("onet"), "onet");
}

#[test]
fn a_text_not_kept_leaves_no_older_one_to_match() {
    let mut app = Apart::new();
    app.edit("one");
    app.set("two").unwrap();
    let long = "x".repeat(20_000);
    app.set(&long).unwrap();
    for i in 0..130 {
        let (_, count) = app.set(&format!("{long}{i}")).unwrap();
        app.take(count);
    }
    let typed = format!("{long}129!");
    assert_eq!(app.edit(&typed), typed);
}

#[test]
fn a_value_set_with_a_selection_leaves_the_edit_as_typed() {
    // A completion, its end selected: the key would have gone over that.
    let select = |app: &mut Apart, start, end| {
        let prop = Prop::Selection(start, end);
        app.core.apply(Op::SetProp { id: 2, prop }).unwrap();
    };
    let mut app = Apart::new();
    app.edit("he");
    select(&mut app, 2, 5);
    app.set("hello").unwrap();
    assert_eq!(app.edit("hel"), "hel");
    assert_eq!(app.sent(), None);
    // A caret at the end is where the key goes.
    let mut app = Apart::new();
    app.edit("one");
    select(&mut app, 3, 3);
    app.set("").unwrap();
    assert_eq!(app.edit("onet"), "t");
}

#[test]
fn a_second_return_before_a_recalled_draft_is_emptied_sends_nothing() {
    let mut app = Apart::new();
    app.edit("o");
    let (_, count) = app.set("recalled").unwrap();
    app.take(count);
    assert_eq!(returned(&mut app.core, "recalled", app.count), None);
    app.set("").unwrap();
    let submitted = returned(&mut app.core, "recalled", app.count);
    assert_eq!(submitted.as_deref(), Some(""));
}
