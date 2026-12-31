import { Input, MenuButton } from "nsh/base";
import { keyboardFrame, mount, signal, Text, View } from "nsh";

/** A menu button and a field laid out above the keyboard, and every keyboard
 * height the app hears of. A press on `arm` has the field do without the
 * suggestion bar a little later, while the menu is open. */
function App() {
  const picked = signal("none");
  const bar = signal(true);
  const heights: number[] = [];
  const hear = () => {
    heights.push(Math.round(keyboardFrame().height));
    return heights.join(" ");
  };
  return (
    <View style={{ flex: 1, paddingTop: 80, backgroundColor: "#ffffff" }}>
      <Text testID="heights">{`heights:${hear()}`}</Text>
      <Text>{`picked:${picked()}`}</Text>
      <View
        testID="arm"
        role="button"
        onPress={() => {
          setTimeout(() => bar.set(false), 3000);
        }}
        style={{ height: 44 }}
      >
        <Text>{`bar:${bar()}`}</Text>
      </View>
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
      <Input testID="field" autoCorrect={bar()} spellCheck={bar()} style={{ height: 44, backgroundColor: "#eeeeee" }} />
      <View style={{ height: keyboardFrame().height }} />
    </View>
  );
}

mount(App);
