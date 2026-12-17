//! `nsh/base`'s roving groups (`Toolbar`, `Tabs`, `RadioGroup`,
//! `ToggleGroup`) mount from TSX without writing a signal in a component
//! body or an effect: debug builds warn of each such write (#6360).

use nsh_core::platform::Os;
use nsh_engine::Environment;

use crate::{
    components::{shows, start_with, until},
    logs,
};

const APP: &str = r#"import { mount, signal, Text } from "nsh";
import { Button, Radio, RadioGroup, Tab, Tabs, Toggle, ToggleGroup, Toolbar } from "nsh/base";
import { Window } from "nsh/desktop";
console.log("roving app starts");
const tab = signal("a");
const radio = signal("x");
const bold = signal(false);
mount(() => (
  <Window id="main">
    <Toolbar>
      <Button onPress={() => {}}><Text>Back</Text></Button>
      <Button onPress={() => {}}><Text>Forward</Text></Button>
    </Toolbar>
    <ToggleGroup>
      <Toggle pressed={bold()} onPressedChange={(on) => bold.set(on)}><Text>B</Text></Toggle>
      <Toggle><Text>I</Text></Toggle>
    </ToggleGroup>
    <Tabs>
      <Tab selected={tab() === "a"} onPress={() => tab.set("a")}><Text>A</Text></Tab>
      <Tab selected={tab() === "b"} onPress={() => tab.set("b")}><Text>B tab</Text></Tab>
    </Tabs>
    <RadioGroup accessibilityLabel="Pick">
      <Radio checked={radio() === "x"} onChange={() => radio.set("x")}><Text>X</Text></Radio>
      <Radio checked={radio() === "y"} onChange={() => radio.set("y")}><Text>Y</Text></Radio>
    </RadioGroup>
    <Text>Roving mounted</Text>
  </Window>
));
"#;

#[test]
fn roving_groups_mount_without_signal_write_warnings() {
    logs::capture();
    let (_engine, rx) = start_with(
        APP,
        Environment {
            os: Os::MacOs,
            ..Environment::default()
        },
        None,
        None,
    );
    let batches = until(&rx, |b| shows(b, "Roving mounted"));
    assert!(
        batches.iter().any(|b| shows(b, "Roving mounted")),
        "the app mounted"
    );
    // Only this engine's lines: the engines of other tests in this process
    // can write signals in effects and warn of it.
    let warned =
        logs::lines_containing_on_thread_of("roving app starts", "a signal was written in");
    assert!(warned.is_empty(), "{warned:?}");
}
