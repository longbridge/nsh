import { keymap, mount, signal, Text, View } from "nsh";
import { Editor, type EditorRef } from "nsh/base";

mount(() => {
  const enabled = signal(true);
  const value = signal("");
  let editor!: EditorRef;
  keymap.bind("f5", () => enabled.set(!enabled()), { when: "always" });
  return (
    <View style={{ flex: 1 }}>
      <Editor
        ref={r => (editor = r)}
        accessibilityLabel="Code"
        completion={enabled()}
        onCompletionRequest={({ id }) => editor.presentCompletions(id, [{ label: "print" }])}
        onChange={e => value.set(e.value)}
        style={{ height: 240 }}
      />
      <Text>{enabled() ? "Completion on" : "Completion off"}</Text>
      <Text>{`Value ${JSON.stringify(value())}`}</Text>
    </View>
  );
});
