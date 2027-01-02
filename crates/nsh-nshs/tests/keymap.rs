//! `keymap` (`nsh`) on nshs (`runtime/keymap.ts`): labels, bindings
//! reaching the core as the root's table, the platform's key commands
//! running their handlers, unbinding (by the returned function and with
//! the owner), the action keymap (`bind(keystroke, action)`, `load`) and
//! `onAction`.

use nsh_core::{
    EventKind, EventPayload, Op, PayloadValue, Prop, ROOT_ID,
    keymap::{KeyBinding, Keymap, Keystroke, OverFocused},
    platform::{Environment, Os},
};

fn take(app: &mut nsh_nshs::App) -> Vec<Op> {
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    ops
}

/// The log the fixture shows (its last text).
fn log(ops: &[Op]) -> String {
    ops.iter()
        .filter_map(|op| match op {
            Op::CreateText { text, .. } | Op::SetText { text, .. } if text != "child" => {
                Some(text.clone())
            }
            _ => None,
        })
        .next_back()
        .unwrap_or_default()
}

/// The last table sent to the core.
fn table(ops: &[Op]) -> Option<Keymap> {
    ops.iter()
        .filter_map(|op| match op {
            Op::SetProp {
                id: ROOT_ID,
                prop: Prop::Keymap(k),
            } => Some((**k).clone()),
            _ => None,
        })
        .next_back()
}

fn key(text: &str) -> Keystroke {
    Keystroke::parse_with(text, false).unwrap()
}

fn find(table: &Keymap, text: &str) -> Option<KeyBinding> {
    table
        .bindings()
        .iter()
        .find(|b| b.keystroke == key(text))
        .copied()
}

fn press(app: &mut nsh_nshs::App, id: u32) -> Vec<Op> {
    app.dispatch_event(
        ROOT_ID,
        EventKind::KeyCommand,
        &EventPayload::Value(PayloadValue::Number(f64::from(id))),
    );
    take(app)
}

fn start(path: &str, source: &str) -> nsh_nshs::App {
    let _ = env_logger::builder().is_test(true).try_init();
    let env = Environment {
        os: Os::Windows,
        ..Environment::default()
    };
    match nsh_nshs::App::start_with(path, source, &[], &env) {
        Ok(app) => app,
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn keymap_binds_runs_and_unbinds() {
    let path =
        format!("{}/tests/fixtures/keymap.tsx", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
    let mut app = start(&path, &std::fs::read_to_string(&path).unwrap());
    let ops = take(&mut app);
    let lines = log(&ops);
    let lines: Vec<&str> = lines.lines().collect();
    assert_eq!(lines[0], "label Ctrl+K Ctrl+Shift+L F5");
    assert!(
        lines[1].starts_with("TypeError: keymap.label: "),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].starts_with("TypeError: keymap.bind: \"alt+f4\" cannot be bound"),
        "{}",
        lines[2]
    );
    assert_eq!(
        lines[3],
        "TypeError: keymap.bind: when must be \"always\" or \"notEditing\", not \"never\""
    );
    assert_eq!(lines[4], "for [\"ctrl+shift+r\"] [\"ctrl+]\"]");

    // The root listens to key commands, and the table has every binding.
    assert!(ops.iter().any(|op| matches!(
        op,
        Op::Listen {
            id: ROOT_ID,
            event: EventKind::KeyCommand,
            enabled: true
        }
    )));
    let t = table(&ops).expect("a table");
    let k = find(&t, "ctrl+k").expect("mod+k");
    assert!(!k.repeat && !k.pass_through && k.in_text);
    let one = find(&t, "ctrl+1").expect("ctrl+1");
    assert!(one.repeat && one.in_text);
    let escape = find(&t, "escape").expect("escape");
    let f5 = find(&t, "f5").expect("the child's f5");
    assert!(f5.pass_through);
    assert_eq!(f5.over_focused, OverFocused::Pointer);
    // The actions with handlers are bound, above `bind`'s own ids; the one
    // without a handler (`app::Outdent`) is not.
    let rename = find(&t, "ctrl+shift+r").expect("app::Rename");
    let indent = find(&t, "ctrl+]").expect("app::Indent");
    assert!(rename.id >= 1 << 30 && indent.id >= 1 << 30);
    assert!(k.id < 1 << 30);
    assert!(find(&t, "ctrl+[").is_none());

    // Key commands run the handlers, with the keystroke as written.
    let ops = press(&mut app, k.id);
    assert!(log(&ops).ends_with("key mod+k"), "{}", log(&ops));
    let ops = press(&mut app, one.id);
    assert!(log(&ops).ends_with("key ctrl+1"));
    let ops = press(&mut app, f5.id);
    assert!(log(&ops).ends_with("f5"));
    // The newest handler of an action runs.
    let ops = press(&mut app, rename.id);
    assert!(
        log(&ops).ends_with("action app::Rename ctrl+shift+r true"),
        "{}",
        log(&ops)
    );
    // With the args from the table; the handler removes itself.
    let ops = press(&mut app, indent.id);
    assert!(
        log(&ops).ends_with("action app::Indent ctrl+] 2"),
        "{}",
        log(&ops)
    );
    let t = table(&ops).expect("the table without app::Indent");
    assert!(find(&t, "ctrl+]").is_none());
    assert!(find(&t, "ctrl+shift+r").is_some());

    // Escape unbinds mod+k and removes the child, whose f5 goes with it.
    let ops = press(&mut app, escape.id);
    assert!(log(&ops).ends_with("escape"));
    let t = table(&ops).expect("a table");
    assert!(find(&t, "ctrl+k").is_none());
    assert!(find(&t, "f5").is_none());
    assert!(find(&t, "ctrl+1").is_some());
    // A binding removed since the platform matched it does nothing.
    let ops = press(&mut app, k.id);
    assert_eq!(log(&ops), "");
}

/// F2 makes an effect bind Tab and ten digits again, and F3's action goes once
/// it ran.
const AGAIN: &str = r#"import { effect, keymap, mount, signal, Text } from "nsh";

const count = signal(0);
const log = signal("");
keymap.bind("f2", (): void => count.set(count() + 1));
effect(() => {
  const n = count();
  keymap.bind("tab", (): void => log.set(`tab ${n}`));
  const digits: Record<string, () => void> = {};
  for (let i = 0; i < 10; i++) digits[`ctrl+${i}`] = (): void => log.set(`digit ${i} ${n}`);
  keymap.bind(digits);
});
keymap.load([{ bindings: { f3: "app::Close", f4: "app::Save" } }]);
const close = keymap.onAction("app::Close", (): void => close());
keymap.onAction("app::Save", (): void => log.set("save"));
mount(() => <Text>{log()}</Text>);
"#;

#[test]
fn a_key_matched_before_a_shortcut_was_bound_again_runs_it() {
    let mut app = start("Again.tsx", AGAIN);
    let first = table(&take(&mut app)).expect("a table");
    let id = |key: &str| find(&first, key).expect(key).id;
    for n in 1..=2 {
        let ops = press(&mut app, id("f2"));
        assert!(table(&ops).is_none(), "the platform has this table");
        assert_eq!(log(&press(&mut app, id("tab"))), format!("tab {n}"));
        for i in [0, 9] {
            let ops = press(&mut app, id(&format!("ctrl+{i}")));
            assert_eq!(log(&ops), format!("digit {i} {n}"));
        }
    }
    let ops = press(&mut app, id("f3"));
    assert!(find(&table(&ops).expect("a table"), "f3").is_none());
    assert_eq!(log(&press(&mut app, id("f4"))), "save");
}
