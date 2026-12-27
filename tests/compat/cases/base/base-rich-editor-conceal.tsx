// Conceal the delimiters around a two-unit character. The ranges follow
// an edit before them, and clearing them leaves that edit next to undo.
import { Text, View } from "nsh";
import { RichEditor, RichEditorPlugin, createRichEditor, insertText, starterKit, undo } from "nsh/base";

export default function BaseRichEditorConceal() {
  const editor = createRichEditor({
    content: "See **🌙** tonight",
    plugins: [starterKit(), new RichEditorPlugin("syntax")],
  });
  editor.setDecorations("syntax", [
    { kind: "conceal", from: 5, to: 7 },
    { kind: "conceal", from: 9, to: 11 },
  ]);
  return (
    <View style={{ gap: 4 }}>
      <RichEditor editor={editor} style={{ height: 80 }} />
      <View onPress={() => editor.run(insertText("Plan: "))}>
        <Text>InsertBeforeSyntax</Text>
      </View>
      <View onPress={() => editor.setDecorations("syntax", [])}>
        <Text>RevealSyntax</Text>
      </View>
      <View onPress={() => editor.run(undo())}>
        <Text>UndoInsert</Text>
      </View>
    </View>
  );
}
