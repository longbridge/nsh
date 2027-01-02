import { mount, signal, Text, View } from "nsh";

/** A view that takes taps and long presses, with a view and a text at its
 * top that take only long presses: what was heard, in order. */
function App() {
  const heard = signal("");
  const hear = (what: string) => heard.update((before) => `${before} ${what}`);
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{`Heard:${heard()}`}</Text>
      <View
        testID="outer"
        onPress={() => hear("tap")}
        onLongPress={() => hear("outer")}
        style={{ width: 240, height: 360, backgroundColor: "#dddddd" }}
      >
        <View
          testID="view"
          onLongPress={() => hear("view")}
          style={{ width: 120, height: 80, backgroundColor: "#93c5fd" }}
        />
        <Text testID="text" onLongPress={() => hear("text")}>
          Hold this text
        </Text>
      </View>
    </View>
  );
}

mount(App);
