import { keymap, mount, signal, Text, View } from "nsh";

/** Shortcuts on Escape and on U, and a pad that shows the keys it hears once
 * it has the focus: the one on Escape lets the key through to it. */
function App() {
  const fired = signal("none");
  const heard = signal("");
  keymap.bind("escape", () => fired.set("escape"), { passThrough: true });
  keymap.bind("u", () => fired.set("u"));
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{`fired:${fired()}`}</Text>
      <Text>{`heard:${heard()}`}</Text>
      <View
        testID="pad"
        focusable
        onKeyDown={(e) => heard.update((keys) => `${keys} ${e.key}/${e.code}`)}
        style={{ height: 40, backgroundColor: "#eeeeee", margin: 4 }}
      >
        <Text>pad</Text>
      </View>
    </View>
  );
}

mount(App);
