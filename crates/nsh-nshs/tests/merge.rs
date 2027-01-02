//! A component's spread made by a call (`<Box {...handlers()} />`): the
//! call is made once for all the props it gives, and again when a signal it
//! read changes. And on a host element: which of the attributes and spreads
//! giving a prop counts, when they change.

use nsh_core::{EventKind, EventPayload, NodeId, Op, Prop};

fn take(app: &mut nsh_nshs::App) -> Vec<Op> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops
}

#[test]
fn spread_call_made_once() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/merge.tsx").replace('\\', "/");
    let source = std::fs::read_to_string(&path).unwrap();
    let mut app = match nsh_nshs::App::start(&path, &source) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    };
    let ops = take(&mut app);
    let press = ops
        .iter()
        .find_map(|op| match op {
            Op::Listen {
                id,
                event: EventKind::Press,
                enabled: true,
            } => Some(*id),
            _ => None,
        })
        .expect("a pressable");
    app.dispatch_event(press, EventKind::Press, &EventPayload::None);
    let ops = take(&mut app);
    let texts: Vec<&str> = ops
        .iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["made 1"], "{ops:#?}");
    // The style read the signal: the spread was made again.
    assert!(
        ops.iter().any(|op| matches!(op, Op::SetStyle { .. })),
        "{ops:#?}"
    );
}

/// An app of `source`'s module code, `body` being what its `App` returns in
/// a view that calls `go` when pressed.
fn start(name: &str, code: &str, body: &str) -> (nsh_nshs::App, NodeId, Vec<Op>) {
    let source = format!(
        r#"import {{ mount, signal, Text, View, type ViewProps, type ViewRef }} from "nsh";
import {{ Input, type InputProps }} from "nsh/base";
type Named = {{ testID?: string; accessibilityLabel?: string }};
{code}
mount(() => <View onPress={{() => go()}}>{body}</View>);
"#
    );
    let dir = std::env::temp_dir().join(format!("nsh-merge-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.tsx"));
    std::fs::write(&path, &source).unwrap();
    let path = path.to_string_lossy().replace('\\', "/");
    let mut app = nsh_nshs::App::start(&path, &source).unwrap_or_else(|e| panic!("{e}"));
    let ops = take(&mut app);
    let press = pressed(&ops)[0];
    (app, press, ops)
}

/// The views listening to presses, the outermost first.
fn pressed(ops: &[Op]) -> Vec<NodeId> {
    let mut ids: Vec<NodeId> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Listen {
                id,
                event: EventKind::Press,
                enabled: true,
            } => Some(*id),
            _ => None,
        })
        .collect();
    ids.sort_unstable();
    ids
}

fn press(app: &mut nsh_nshs::App, id: NodeId) -> Vec<Op> {
    app.dispatch_event(id, EventKind::Press, &EventPayload::None);
    take(app)
}

/// The `testID`s set, one after the other.
fn ids(ops: &[Op]) -> Vec<Option<&str>> {
    ops.iter()
        .filter_map(|op| match op {
            Op::SetProp {
                prop: Prop::TestId(id),
                ..
            } => Some(id.as_deref()),
            _ => None,
        })
        .collect()
}

/// The texts of the inputs set, one after the other.
fn values(ops: &[Op]) -> Vec<&str> {
    ops.iter()
        .filter_map(|op| match op {
            Op::SetProp {
                prop: Prop::Value(text),
                ..
            } => Some(&**text),
            _ => None,
        })
        .collect()
}

#[test]
fn attribute_changing_under_a_later_spread() {
    let (mut app, go, ops) = start(
        "attribute",
        r#"const a = signal("a1");
const over = signal<Named>({ testID: "over" });
let step = 0;
const go = (): void => { if (step++ === 0) a.set("a2"); else over.set({}); };"#,
        "<View testID={a()} {...over()} />",
    );
    assert_eq!(ids(&ops).last(), Some(&Some("over")));
    assert_eq!(ids(&press(&mut app, go)), [None; 0]);
    // Without the spread's, it is what the attribute is by now.
    assert_eq!(ids(&press(&mut app, go)), [Some("a2")]);
}

#[test]
fn spread_changing_under_a_later_spread() {
    let (mut app, go, ops) = start(
        "spreads",
        r#"const a = signal<Named>({ testID: "a1" });
const b = signal<Named>({ testID: "b1" });
let step = 0;
const go = (): void => {
  step++;
  if (step === 1) a.set({ testID: "a2" });
  else if (step === 2) b.set({});
  else if (step === 3) a.set({ testID: "a3" });
  else if (step === 4) b.set({ testID: "b2" });
  else a.set({});
};"#,
        "<View {...a()} {...b()} />",
    );
    assert_eq!(ids(&ops).last(), Some(&Some("b1")));
    assert_eq!(ids(&press(&mut app, go)), [None; 0]);
    assert_eq!(ids(&press(&mut app, go)), [Some("a2")]);
    assert_eq!(ids(&press(&mut app, go)), [Some("a3")]);
    assert_eq!(ids(&press(&mut app, go)), [Some("b2")]);
    assert_eq!(ids(&press(&mut app, go)), [None; 0]);
}

#[test]
fn spread_leaving_a_prop_to_an_earlier_attribute() {
    let (mut app, go, ops) = start(
        "constant",
        r#"const over = signal<Named>({ testID: "over" });
const go = (): void => over.set({});
const Box = (props: ViewProps): JSX.Element => <View testID="inner" {...props} />;"#,
        r#"<View testID="base" {...over()} /><Box {...over()} />"#,
    );
    assert_eq!(
        ids(&ops).iter().filter(|id| **id == Some("over")).count(),
        2
    );
    let ops = press(&mut app, go);
    let mut set = ids(&ops);
    set.sort_unstable();
    assert_eq!(set, [Some("base"), Some("inner")]);
}

/// The handlers of an element are of one call of the spread's source, made
/// once for each change.
#[test]
fn spread_source_called_once_under_attributes() {
    let (mut app, go, ops) = start(
        "calls",
        r#"const n = signal(0);
const said = signal("");
let calls = 0;
const look = (): ViewProps => {
  calls++;
  const mine = calls;
  let laid = 0;
  return { accessibilityLabel: "l" + n(), onLayout: () => { laid = mine; }, onPress: () => said.set(`${laid} of ${calls}`) };
};
const go = (): void => n.set(n() + 1);"#,
        "<View testID={`t${n()}`} role=\"button\" {...look()} /><Text>{said()}</Text>",
    );
    let view = pressed(&ops)[1];
    press(&mut app, go);
    press(&mut app, go);
    app.dispatch_event(
        view,
        EventKind::Layout,
        &EventPayload::Layout(Default::default()),
    );
    let ops = press(&mut app, view);
    assert!(
        ops.iter()
            .any(|op| matches!(op, Op::SetText { text, .. } if text.as_str() == "3 of 3")),
        "{ops:#?}"
    );
}

/// Every `ref` gets the element; the tooltip before a spread is built once.
#[test]
fn refs_and_tooltips_before_a_spread() {
    let (mut app, go, _) = start(
        "refs",
        r#"let own: ViewRef | undefined;
let given: ViewRef | undefined;
let built = 0;
const n = signal(0);
const said = signal("");
const Tip = (): JSX.Element => { built++; return <Text>tip</Text>; };
const look = (): ViewProps => ({ accessibilityLabel: "l" + n(), ref: (v: ViewRef) => { given = v; } });
const go = (): void => {
  n.set(n() + 1);
  said.set(`${own !== undefined && own === given} ${built}`);
};"#,
        "<View ref={own} testID={`t${n()}`} tooltip={<Tip />} {...look()} /><Text>{said()}</Text>",
    );
    let ops = press(&mut app, go);
    assert!(
        ops.iter()
            .any(|op| matches!(op, Op::SetText { text, .. } if text.as_str() == "true 1")),
        "{ops:#?}"
    );
    for _ in 0..2 {
        let ops = press(&mut app, go);
        assert!(
            !(ops.iter()).any(|op| matches!(op, Op::Create { .. } | Op::SetText { .. })),
            "{ops:#?}"
        );
    }
    let (mut app, go, ops) = start(
        "tooltips",
        r#"let built = 0;
const over = signal<ViewProps>({});
const Tip = (props: { of: string }): JSX.Element => { built++; return <Text>{props.of}</Text>; };
let step = 0;
const go = (): void => over.set(step++ === 0 ? { tooltip: "other" } : {});"#,
        "<View tooltip={<Tip of=\"own\" />} {...over()} />",
    );
    let tip = |ops: &[Op]| -> Vec<String> {
        ops.iter()
            .filter_map(|op| match op {
                Op::SetProp {
                    prop: Prop::Tooltip(tip),
                    ..
                } => Some(format!("{tip:?}")),
                _ => None,
            })
            .collect()
    };
    let own = tip(&ops);
    assert_eq!(own.len(), 1, "{ops:#?}");
    assert_ne!(tip(&press(&mut app, go)), own);
    assert_eq!(tip(&press(&mut app, go)), own);
    // One given by a function is followed, and stays under the spread's too.
    let (mut app, go, ops) = start(
        "followed",
        r#"const on = signal(false);
const over = signal<ViewProps>({ tooltip: "over" });
const tip = (): JSX.Element => on() ? <Text>on</Text> : <Text>off</Text>;
let step = 0;
const go = (): void => { if (step++ === 1) over.set({}); else on.set(!on()); };"#,
        "<View tooltip={tip} {...over()} />",
    );
    assert_eq!(tip(&ops).len(), 2, "{ops:#?}");
    for shown in [0, 1, 1] {
        let ops = press(&mut app, go);
        assert_eq!(tip(&ops).len(), shown, "{ops:#?}");
    }
}

/// An attribute giving no text leaves a later spread's alone, also where the
/// user typed before the spread gave it.
#[test]
fn input_text_not_cleared_by_an_attribute_giving_none() {
    let (mut app, go, ops) = start(
        "cleared",
        r#"const a = signal<{ t?: string }>({});
const over = signal<InputProps>({});
let step = 0;
const go = (): void => { if (step++ === 0) over.set({ value: "over" }); else a.set({}); };"#,
        "<Input value={a().t} {...over()} />",
    );
    let input = input(&ops);
    app.dispatch_event(input, EventKind::ChangeText, &typed());
    take(&mut app);
    assert_eq!(values(&press(&mut app, go)), ["over"]);
    assert_eq!(values(&press(&mut app, go)), [""; 0]);
}

/// The text of a spread's call is under a later plain object's as well.
#[test]
fn input_text_of_a_spread_under_a_plain_one() {
    let (mut app, go, ops) = start(
        "plain",
        r#"const a = signal<InputProps>({ value: "a1" });
const plain: InputProps = { value: "plain" };
let step = 0;
const go = (): void => a.set(step++ === 0 ? { value: "a2" } : {});"#,
        "<Input {...a()} {...plain} />",
    );
    assert_eq!(values(&ops).last(), Some(&"plain"));
    for _ in 0..2 {
        assert_eq!(values(&press(&mut app, go)), [""; 0]);
    }
}

/// A prop given as `undefined` is unset where it is written, before those
/// after it (which may set the same: a platform's props).
#[test]
fn undefined_in_a_spread_unsets_in_order() {
    let (mut app, go, _) = start(
        "order",
        r#"const on = signal(true);
const look = (): ViewProps => ({ testID: on() ? "id" : undefined, hitSlop: on() ? 1 : 2 });
const go = (): void => on.set(!on());"#,
        "<View {...look()} />",
    );
    let ops = press(&mut app, go);
    assert_eq!(ids(&ops), [None]);
    let at = |is: fn(&Prop) -> bool| {
        ops.iter()
            .position(|op| matches!(op, Op::SetProp { prop, .. } if is(prop)))
    };
    let unset = at(|p| matches!(p, Prop::TestId(None)));
    let after = at(|p| matches!(p, Prop::HitSlop(_)));
    assert!(unset.is_some() && unset < after, "{ops:#?}");
    assert_eq!(ids(&press(&mut app, go)), [Some("id")]);
}

/// Three spreads: the last one giving the prop counts, whichever changes.
#[test]
fn three_spreads_giving_and_dropping_a_prop() {
    let (mut app, go, ops) = start(
        "three",
        r#"const a = signal<Named>({ testID: "a1" });
const b = signal<Named>({ testID: "b1" });
const c = signal<Named>({ testID: "c1" });
let step = 0;
const go = (): void => {
  step++;
  if (step === 1) b.set({});
  else if (step === 2) c.set({});
  else if (step === 3) b.set({ testID: "b2" });
  else if (step === 4) a.set({ testID: "a2" });
  else if (step === 5) { b.set({}); c.set({ testID: "c2" }); }
  else if (step === 6) { c.set({}); a.set({ testID: "a3" }); }
  else a.set({});
};"#,
        "<View {...a()} {...b()} {...c()} />",
    );
    assert_eq!(ids(&ops).last(), Some(&Some("c1")));
    let shown: [&[Option<&str>]; 7] = [
        &[],
        &[Some("a1")],
        &[Some("b2")],
        &[],
        &[Some("c2")],
        &[Some("a3")],
        &[None],
    ];
    for shown in shown {
        let ops = press(&mut app, go);
        // (In one update, a value may be written over by the next.)
        assert_eq!(ids(&ops).last(), shown.last(), "{ops:#?}");
    }
}

/// The input made.
fn input(ops: &[Op]) -> NodeId {
    (ops.iter())
        .find_map(|op| match op {
            Op::Create {
                id,
                tag: nsh_core::Tag::Input,
            } => Some(*id),
            _ => None,
        })
        .expect("an input")
}

fn typed() -> EventPayload {
    EventPayload::Text {
        text: "typed".into(),
        count: 1,
    }
}

/// What the user types goes over the text that shows, whoever gives it.
#[test]
fn input_text_under_a_later_spread() {
    let (mut app, go, ops) = start(
        "input",
        r#"const a = signal("a1");
const over = signal<InputProps>({ value: "over" });
let step = 0;
const go = (): void => {
  step++;
  if (step === 1) a.set("a2");
  else if (step === 2) over.set({});
  else a.set("a2");
};"#,
        "<Input value={a()} {...over()} />",
    );
    assert_eq!(values(&ops).last(), Some(&"over"));
    let input = input(&ops);
    assert_eq!(values(&press(&mut app, go)), [""; 0]);
    assert_eq!(values(&press(&mut app, go)), ["a2"]);
    // (Controlled by the attribute now: writing what it has puts it back.)
    app.dispatch_event(input, EventKind::ChangeText, &typed());
    take(&mut app);
    assert_eq!(values(&press(&mut app, go)), ["a2"]);
}
