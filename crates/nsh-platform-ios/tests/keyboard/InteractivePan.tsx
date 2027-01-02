import { Input } from "nsh/base";
import { keyboardFrame, mount, Scroll, signal, Text, View } from "nsh";

/** Nothing makes room for the keyboard and the input is in no scroll view:
 * the whole content moves up, and down again with a drag of the list. */
function App() {
  const offset = signal(0);
  return (
    <View style={{ flex: 1, backgroundColor: "#ffffff" }}>
      <Scroll
        testID="list"
        keyboardDismissMode="interactive"
        style={{ flex: 1 }}
        onScroll={(e) => offset.set(Math.round(e.offset.y))}
      >
        {Array.from({ length: 60 }, (_, i) => (
          <Text key={i} style={{ height: 40 }}>{`row ${i}`}</Text>
        ))}
      </Scroll>
      <Text>{`keyboard:${keyboardFrame().height > 0 ? "up" : "down"}`}</Text>
      <Text>{`offset:${offset()}`}</Text>
      <View style={{ height: 60, padding: 10, backgroundColor: "#2563eb" }}>
        <Input testID="field" style={{ flex: 1, height: 40 }} />
      </View>
    </View>
  );
}

mount(App);
