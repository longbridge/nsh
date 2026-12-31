import { mount, signal, Text, View } from "nsh";
import { Input, RichEditor } from "nsh/base";
import { Window, Menu } from "nsh/desktop";

function App() {
  const chosen = signal("nothing");
  const typed = signal("");
  Menu.setApplicationMenu([
    {
      label: "File",
      submenu: [
        { label: "New", shortcut: "mod+n", onSelect: () => chosen.set("New") },
        { label: "Find", shortcut: "mod+e", when: "notEditing", onSelect: () => chosen.set("Find") },
        { label: "Save", shortcut: "mod+s", disabled: true, onSelect: () => chosen.set("Save") },
      ],
    },
  ]);
  return (
    <View style={{ flex: 1 }}>
      <Text>{`Chosen: ${chosen()}`}</Text>
      <Input testID="field" value={typed()} onChange={({ value }) => typed.set(value)} />
      <RichEditor accessibilityLabel="Notes" style={{ height: 80 }} />
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
