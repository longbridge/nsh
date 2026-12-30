import { Input } from "nsh/base";
import { mount, Scroll, signal, Text, View } from "nsh";

/** A field in a scroll view that keeps the keyboard for handled taps, with a
 * view and a text that take only long presses, and a button. */
function App() {
  const focus = signal("none");
  const holds = signal(0);
  const presses = signal(0);
  const row = { height: 48, marginTop: 12, backgroundColor: "#dddddd" };
  return (
    <View style={{ flex: 1, paddingTop: 64, paddingHorizontal: 16, backgroundColor: "#ffffff" }}>
      <Text>{`focus:${focus()}`}</Text>
      <Text>{`holds:${holds()}`}</Text>
      <Text>{`presses:${presses()}`}</Text>
      <Scroll keyboardShouldPersistTaps="handled" style={{ flex: 1 }}>
        <Input
          testID="field"
          onFocus={() => focus.set("field")}
          onBlur={() => focus.set("none")}
          style={{ height: 40, padding: 8, backgroundColor: "#eeeeee" }}
        />
        <View testID="held" onLongPress={() => holds.set(holds() + 1)} style={row} />
        <Text testID="held-text" onLongPress={() => holds.set(holds() + 1)} style={row}>
          Hold this text
        </Text>
        <View testID="button" onPress={() => presses.set(presses() + 1)} style={row} />
      </Scroll>
    </View>
  );
}

mount(App);
