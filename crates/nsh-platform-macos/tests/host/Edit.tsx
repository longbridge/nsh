// An `Editor` under an application menu with the Edit roles: its own undo
// and redo (Command+Z, Shift+Command+Z) must still work with the menu's
// Undo and Redo around. `Edit.test.tsx` runs it on the macOS host.
import { Clipboard, mount, signal, Text, View, WebView } from "nsh";
import { Editor, Input } from "nsh/base";
import { Menu, Window } from "nsh/desktop";

function App() {
  const text = signal("one");
  const field = signal("");
  const area = signal("");
  const length = signal(0);
  const html = signal("");
  const initial = signal("pending");
  Clipboard.readText().then((value) => initial.set(value));
  const real = signal("asking");
  WebView.inputAvailable().then((available) => real.set(`${available}`));
  Menu.setApplicationMenu([
    { label: "Fixture", submenu: [{ role: "quit" }] },
    {
      label: "Edit",
      submenu: [
        { role: "undo" }, { role: "redo" }, { type: "separator" },
        { role: "cut" }, { role: "copy" }, { role: "paste" }, { role: "selectAll" },
      ],
    },
  ]);
  return (
    <View style={{ flex: 1, padding: 16, gap: 8 }}>
      <Text>{`Real host: ${real()}`}</Text>
      <Text>{`Text: ${text()}`}</Text>
      <View style={{ height: 120 }}>
        <Editor class="flex-1" defaultValue="one" accessibilityLabel="Notes" onChange={({ value }) => text.set(value)} />
      </View>
      <Text>{`Initial: [${initial()}]`}</Text>
      <Text>{`Field: [${field()}]`}</Text>
      <Input testID="field" style={{ height: 32 }} onChange={(e) => field.set(e.value)} />
      <Text>{`Area: [${area()}]`}</Text>
      <Input
        testID="area"
        multiline
        style={{ height: 56 }}
        onChange={(e) => area.set(e.value)}
        onPaste={(e) => html.set(e.html ?? "")}
      />
      <View testID="write" onPress={() => {
        Clipboard.write({ text: "bold", html: "<b>bold</b>" });
      }}>
        <Text>{`HTML: [${html()}]`}</Text>
      </View>
      <Text>{`Masked length: ${length()}`}</Text>
      <Input testID="masked" masked style={{ height: 32 }} onChange={(e) => length.set(e.value.length)} />
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
