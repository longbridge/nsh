// Conceal the delimiters around a two-unit character. The ranges follow
// edits, and clearing them leaves the last edit next to undo.
import { Text, View } from "nsh";
import { RichEditor, RichEditorPlugin, createRichEditor, starterKit, undo } from "nsh/base";

export default function BaseRichEditorConceal() {
  const editor = createRichEditor({
    content: "See **🌙** tonight",
    plugins: [starterKit(), new RichEditorPlugin("syntax")],
  });
  editor.setDecorations("syntax", [
    { kind: "inline", from: 5, to: 7, attrs: { style: "display: none" } },
    { kind: "inline", from: 9, to: 11, attrs: { style: "display: none" } },
  ]);
  return (
    <View style={{ gap: 4 }}>
      <RichEditor editor={editor} accessibilityLabel="Syntax" style={{ height: 80 }} />
      <View onPress={() => editor.setDecorations("syntax", [])}>
        <Text>RevealSyntax</Text>
      </View>
      <View onPress={() => editor.run(undo())}>
        <Text>UndoInsert</Text>
      </View>
    </View>
  );
}
