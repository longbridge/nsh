// A case of the API's test suite (docs/dev/compatibility.md): a selection
// of an `Editor` stays on its text when the app sets another `value`: a
// line added above moves it down, and a wider character in its place
// leaves it on that character's start, never inside it.
import { Text, View, signal } from "nsh";
import { Editor, type EditorRef } from "nsh/base";

export default function BaseEditorValueSelection() {
  const value = signal("one\ntwo");
  const read = signal("none");
  const primary = signal(0);
  let editor!: EditorRef;
  const select = (line: number, start: number, end: number) =>
    editor.setSelections([{ anchor: { line, column: start }, head: { line, column: end } }]);
  return (
    <View>
      <View style={{ height: 100 }}>
        <Editor
          ref={r => (editor = r)}
          value={value()}
          onSelectionChange={({ selections }) => primary.set(selections[selections.length - 1].head.column)}
          style={{ flex: 1 }}
        />
      </View>
      <Text>{() => `Value selection: ${read()}`}</Text>
      <Text>{() => `Primary column: ${primary()}`}</Text>
      <View testID="select" style={{ height: 20 }} onPress={() => select(1, 0, 3)} />
      <View testID="add-line" style={{ height: 20 }} onPress={() => value.set("zero\none\ntwo")} />
      <View
        testID="narrow"
        style={{ height: 20 }}
        onPress={() => {
          value.set("abcd");
          select(0, 0, 2);
        }}
      />
      <View testID="wide" style={{ height: 20 }} onPress={() => value.set("a中a")} />
      <View testID="next" style={{ height: 20 }} onPress={() => editor.run("selectNextOccurrence")} />
      <View
        testID="subword"
        style={{ height: 20 }}
        onPress={() => {
          value.set("HTTPParser__id");
          select(0, 5, 5);
          editor.run("moveSubwordLeft");
          editor.run("selectSubwordRight");
        }}
      />
      <View
        testID="swap"
        style={{ height: 20 }}
        onPress={async () => editor.setSelections((await editor.selections()).reverse())}
      />
      <View
        testID="read"
        style={{ height: 20 }}
        onPress={async () => {
          const all = await editor.selections();
          read.set(all.map(s => `${s.anchor.line}:${s.anchor.column}-${s.head.line}:${s.head.column}`).join(" "));
        }}
      />
    </View>
  );
}
