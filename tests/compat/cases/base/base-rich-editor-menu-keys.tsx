// The keys of a focused RichEditor and the application menu: a key the
// editor uses stays its own, also when a menu item has the same shortcut;
// one it has no use for chooses the item.
import { Text, View, signal } from "nsh";
import { RichEditor, StarterKit, createRichEditor } from "nsh/base";
import { Menu } from "nsh/desktop";

function App() {
  const editor = createRichEditor({ extensions: [StarterKit], content: "Seed" });
  const bold = signal(false);
  editor.on("transaction", () => bold.set(editor.isActive("bold")));
  const chosen = signal("none");
  Menu.setApplicationMenu([
    {
      label: "File",
      submenu: [
        { label: "New", shortcut: "mod+n", onSelect: () => chosen.set("New") },
        { label: "Bookmark", shortcut: "mod+b", onSelect: () => chosen.set("Bookmark") },
      ],
    },
  ]);
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <RichEditor editor={editor} accessibilityLabel="Notes" style={{ height: 120 }} />
      <Text>{`Bold: ${bold()}`}</Text>
      <Text>{`Chosen: ${chosen()}`}</Text>
    </View>
  );
}

export default App;
