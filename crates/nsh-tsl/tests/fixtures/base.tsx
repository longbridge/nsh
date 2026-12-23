// `nsh/base` components on ts-lite: a Rust component with props, children
// and an event, next to the `Input` host element.
import { mount, signal, Text, View } from "nsh";
import { Button, Input } from "nsh/base";
import { Window } from "nsh/desktop";

function App() {
  const presses = signal(0);
  return (
    <View style={{ padding: 16, gap: 8 }}>
      <Input placeholder="Name" />
      <Button disabled={presses() > 2} onPress={() => presses.update((n) => n + 1)}>
        <Text>Pressed {presses()}</Text>
      </Button>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
