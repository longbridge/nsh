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
