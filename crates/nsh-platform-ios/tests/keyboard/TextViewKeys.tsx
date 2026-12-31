import { mount, signal, Text, View } from "nsh";

/** A view that takes text without being an input, and the keys it hears. */
function App() {
  const heard = signal("");
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{`heard:${heard()}`}</Text>
      <View
        testID="pad"
        focusable
        onTextInput={() => {}}
        onKeyDown={(e) => heard.update((keys) => `${keys} ${e.key}`)}
        style={{ height: 40, backgroundColor: "#eeeeee", margin: 4 }}
      >
        <Text>pad</Text>
      </View>
    </View>
  );
}

mount(App);
