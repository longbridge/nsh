import { keymap, mount, signal, Text, View } from "nsh";
import { Dialog } from "nsh/base";
import { Window } from "nsh/desktop";

/** Two buttons, one of which opens a dialog, as Command+K does. */
function App() {
  const open = signal(false);
  const focused = signal("none");
  const heard = (id: string) => ({
    onFocus: () => focused.set(id),
    onBlur: () => {
      if (focused.peek() === id) focused.set("none");
    },
  });
  keymap.bind("mod+k", () => open.set(true));
  return (
    <View style={{ flex: 1, padding: 20, gap: 10 }}>
      <Text>{`Focus: ${focused()}`}</Text>
      <View testID="other" onPress={() => {}} {...heard("other")} style={{ width: 200, height: 30, backgroundColor: "#ac8" }} />
      <View testID="open" onPress={() => open.set(true)} {...heard("open")} style={{ width: 200, height: 30, backgroundColor: "#8ac" }} />
      <View testID="page" style={{ width: 200, height: 30 }} />
      <Dialog open={open()} onOpenChange={(e) => open.set(e.open)}>
        <View style={{ padding: 40, backgroundColor: "#ffffff" }}>
          <Text>Dialog</Text>
        </View>
      </Dialog>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
