import { keymap, mount, signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import { Menu } from "nsh/desktop";

/** The application menu on a hardware keyboard: its shortcuts, one the app's
 * keymap binds too, ones the system's own menu has, a disabled one, and two
 * items with one shortcut (which UIKit refuses). */
function App() {
  const log = signal("");
  const value = signal("");
  const add = (what: string) => () => log.update((l) => l + what);
  const set = (refresh: string) =>
    Menu.setApplicationMenu([
      {
        label: "File",
        submenu: [
          { label: "Refresh", shortcut: "mod+k", onSelect: add(refresh) },
          { label: "Refresh again", shortcut: "mod+k", onSelect: add("[twice]") },
          { label: "Plain", onSelect: add("[plain]") },
          { type: "separator" },
          { label: "Locked", shortcut: "mod+d", disabled: true, onSelect: add("[locked]") },
          { label: "Bound", shortcut: "mod+j", onSelect: add("[menu j]") },
          { label: "Browse", shortcut: "mod+l", when: "notEditing", onSelect: add("[browse]") },
          { role: "close" },
        ],
      },
      {
        label: "Edit",
        submenu: [
          { role: "undo" },
          { role: "copy" },
          { label: "Find", shortcut: "mod+f", onSelect: add("[find]") },
          { label: "Take all", shortcut: "mod+a", onSelect: add("[all]") },
        ],
      },
      { label: "Tabs", submenu: [{ label: "Next", shortcut: "mod+shift+]", onSelect: add("[next]") }] },
    ]);
  keymap.bind("mod+j", add("[keymap j]"));
  set("[refresh]");
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{`log:${log()}`}</Text>
      <Text>{`value:${value()}`}</Text>
      <Input testID="field" value={value()} onChange={(e) => value.set(e.value)} style={{ height: 40 }} />
      <Text testID="change" onPress={() => set("[changed]")}>Change</Text>
      <Text testID="remove" onPress={() => Menu.setApplicationMenu(null)}>Remove</Text>
    </View>
  );
}

mount(App);
