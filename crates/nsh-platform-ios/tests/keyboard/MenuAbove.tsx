import { Input, MenuButton } from "nsh/base";
import { keyboardFrame, mount, signal, Text, View } from "nsh";

/** A menu button and a field laid out above the keyboard, and every keyboard
 * height the app hears of. */
function App() {
  const picked = signal("none");
  const heights: number[] = [];
  const hear = () => {
    heights.push(Math.round(keyboardFrame().height));
    return heights.join(" ");
  };
  return (
    <View style={{ flex: 1, paddingTop: 80, backgroundColor: "#ffffff" }}>
      <Text testID="heights">{`heights:${hear()}`}</Text>
      <Text>{`picked:${picked()}`}</Text>
      <View style={{ flex: 1 }} />
      <MenuButton
        testID="add"
        accessibilityLabel="Add"
        items={[
          { id: "one", label: "One" },
          { id: "two", label: "Two" },
        ]}
        onSelect={({ id }) => picked.set(id)}
        style={{ width: 120, height: 44, backgroundColor: "#dddddd" }}
      >
        <Text>Add</Text>
      </MenuButton>
      <Input testID="field" style={{ height: 44, backgroundColor: "#eeeeee" }} />
      <View style={{ height: keyboardFrame().height }} />
    </View>
  );
}

mount(App);
