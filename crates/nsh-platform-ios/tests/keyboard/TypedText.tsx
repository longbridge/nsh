import { mount, signal, Text, View } from "nsh";

/** A view that takes text without being an input, and what it got. */
function App() {
  const typed = signal("");
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{`typed:${typed()}`}</Text>
      <View
        testID="pad"
        focusable
        onTextInput={(e) => typed.update((text) => `${text}[${e.text}]`)}
        style={{ height: 40, backgroundColor: "#eeeeee", margin: 4 }}
      >
        <Text>pad</Text>
      </View>
    </View>
  );
}

mount(App);
