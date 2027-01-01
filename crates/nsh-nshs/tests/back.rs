//! `BackHandler.on` of `nsh/mobile`: which presses go back natively.

use nsh_core::{Command, EventKind, EventPayload, Op, ROOT_ID, platform::Environment};

const APP: &str = r#"import { mount, signal, Text } from "nsh";
import { BackHandler } from "nsh/mobile";

const presses = signal(0);
BackHandler.on("press", () => {
  presses.update((p) => p + 1);
  return presses() === 1;
});
mount(() => <Text>{`presses ${presses()}`}</Text>);
"#;

#[test]
fn a_press_no_listener_handles_goes_back() {
    let mut app = nsh_nshs::App::start_with(
        "App.tsx",
        APP,
        &[nsh_base::registry()],
        &Environment::default(),
    )
    .unwrap();
    let mut ops = Vec::new();
    app.take_ops(&mut ops);
    let listens = ops.iter().any(|op| {
        matches!(
            op,
            Op::Listen {
                id: ROOT_ID,
                event: EventKind::BackPress,
                enabled: true
            }
        )
    });
    assert!(listens, "the core is told of the listener");
    let mut press = || {
        app.dispatch_event(ROOT_ID, EventKind::BackPress, &EventPayload::None);
        let mut ops = Vec::new();
        app.take_ops(&mut ops);
        let back = |op: &Op| {
            matches!(
                op,
                Op::Command {
                    command: Command::Back,
                    ..
                }
            )
        };
        ops.iter().filter(|op| back(op)).count()
    };
    assert_eq!(press(), 0, "the first press is handled");
    assert_eq!(press(), 1, "the second one is not");
}

/// The first component that listens goes, and another listens after it: the
/// root's events are not that component's.
#[test]
fn presses_arrive_after_the_first_listener_is_gone() {
    const APP: &str = r#"import { mount, onCleanup, signal, Text, View } from "nsh";
import { BackHandler } from "nsh/mobile";

const first = signal(true);
const heard = signal("none");

function First() {
  onCleanup(BackHandler.on("press", () => {
    heard.set("first");
    first.set(false);
    return true;
  }));
  return <View />;
}

function Second() {
  onCleanup(BackHandler.on("press", () => {
    heard.set("second");
    return true;
  }));
  return <View />;
}

mount(() => <View>{first() ? <First /> : <Second />}<Text>{heard()}</Text></View>);
"#;
    let mut app = nsh_nshs::App::start_with(
        "App.tsx",
        APP,
        &[nsh_base::registry()],
        &Environment::default(),
    )
    .unwrap();
    app.take_ops(&mut Vec::new());
    for wanted in ["first", "second"] {
        app.dispatch_event(ROOT_ID, EventKind::BackPress, &EventPayload::None);
        let mut ops = Vec::new();
        app.take_ops(&mut ops);
        assert!(
            ops.iter()
                .any(|op| matches!(op, Op::SetText { text, .. } if *text == wanted)),
            "{wanted}: {ops:?}"
        );
    }
}
