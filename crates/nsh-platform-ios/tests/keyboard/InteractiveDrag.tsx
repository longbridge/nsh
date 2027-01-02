import { Input } from "nsh/base";
import { keyboardFrame, mount, Scroll, signal, Text, View } from "nsh";

/** A composer bar above the keyboard, padded by the keyboard's height, over a
 * list that dismisses the keyboard with an interactive drag (the issue's
 * layout cut down). */
function App() {
  const offset = signal(0);
  return (
    <View style={{ flex: 1, paddingTop: 64, paddingBottom: "env(keyboard-inset-height)", backgroundColor: "#ffffff" }}>
      <Text testID="keyboard">{`keyboard:${keyboardFrame().height > 0 ? "up" : "down"}`}</Text>
      <Text testID="height">{`height:${Math.round(keyboardFrame().height)}`}</Text>
      <Text testID="offset">{`offset:${offset()}`}</Text>
      <Scroll
        testID="list"
        keyboardDismissMode="interactive"
        style={{ flex: 1 }}
        onScroll={(e) => offset.set(Math.round(e.offset.y))}
      >
        {Array.from({ length: 60 }, (_, i) => (
          <View key={i} style={{ height: 40, justifyContent: "center", paddingHorizontal: 16 }}>
            <Text>{`row ${i}`}</Text>
          </View>
        ))}
      </Scroll>
      <View testID="bar" style={{ height: 60, padding: 10, backgroundColor: "#2563eb" }}>
        <Input testID="field" style={{ flex: 1, height: 40 }} />
      </View>
    </View>
  );
}

mount(App);
