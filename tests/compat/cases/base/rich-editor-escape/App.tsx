import { mount, signal, Text, View } from "nsh";
import { createRichEditor, RichEditor, StarterKit } from "nsh/base";

mount(() => {
  const editor = createRichEditor({
    extensions: [StarterKit],
    content: [
      { type: "paragraph", content: [{ type: "text", text: "ab" }] },
      { type: "horizontalRule" },
      { type: "horizontalRule" },
    ],
  });
  const range = signal("");
  return (
    <View style={{ flex: 1 }}>
      <RichEditor
        editor={editor}
        testID="editor"
        style={{ height: 240 }}
        onSelectionChange={({ selection }) => range.set(`${selection.kind} ${selection.from}-${selection.to}`)}
      />
      <Text>{range()}</Text>
    </View>
  );
});
