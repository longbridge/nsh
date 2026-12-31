import { EmojiPicker } from "nsh/base";
import { keyboardFrame, mount, signal, Text, View } from "nsh";

/** An emoji picker at the top of the page, above the software keyboard its
 * search field brings up. */
function App() {
  const chosen = signal("none");
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{keyboardFrame().height > 0 ? "keyboard:up" : "keyboard:down"}</Text>
      <Text>{`chosen:${chosen()}`}</Text>
      <EmojiPicker
        accessibilityLabel="Emoji"
        searchAccessibilityLabel="Search emoji"
        onSelect={({ label }) => chosen.set(label)}
        style={{ height: 240 }}
        searchStyle={{ height: 40 }}
        rowStyle={{ flexDirection: "row" }}
        itemStyle={{ width: 44, height: 44, fontSize: 28 }}
      />
    </View>
  );
}

mount(App);
