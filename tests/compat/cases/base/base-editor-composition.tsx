// `Editor.onCompositionChange` reports an input method's composition as it
// starts and ends, a cancelled one included: after the `onChange` of what it
// committed, and when the app's own text ends it.
import { Text, View, signal } from "nsh";
import { Editor } from "nsh/base";

export default function BaseEditorComposition() {
  const value = signal("Seed");
  const heard = signal<string[]>([]);
  return (
    <View>
      <Editor
        accessibilityLabel="EditorCompositionSink"
        value={value()}
        style={{ height: 120 }}
        onChange={(e) => {
          value.set(e.value);
          heard.set([...heard(), e.value]);
        }}
        onCompositionChange={({ composing }) => heard.set([...heard(), String(composing)])}
      />
      <View testID="replace" style={{ height: 20 }} onPress={() => value.set("Replaced")} />
      <Text>{`Heard: ${heard().join(",")}`}</Text>
      <Text>{`Text: ${value()}`}</Text>
    </View>
  );
}
