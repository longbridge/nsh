// A case of the API's test suite (docs/dev/compatibility.md): the folds and
// the line at the top an `Editor` of `nsh/base` takes with its text
// (`folds`, `scrollPosition`). In an editor of 20 point rows 200 points
// tall, a text of 100 lines given with the lines under line 52 through
// line 60 folded and line 50 at the top shows line 50 first with those
// folds (the app gave them: it hears of none); a new text given
// with other folds and another line at the top (`value`, `folds` and
// `scrollPosition` set together) shows that line first and those folds.
// A new text given with other folds and no line at the top, after the
// reader scrolled to line 30 and unfolded, shows line 30 (the scroll it was
// at) and those folds,
// and the app hears of no fold the text before it had: the props of one
// update reach the editor together, so the folds and the line of the text
// before the switch are not put on the new one. A text given without them
// would keep the scroll and the folds the editor has.
// A new text given with a line at the top from a `batch` the app opens after
// an `await` (no listener) shows that line at the top: the line at the top is
// a prop, so it needs no method call ordered after the text.
// Other folds and a line at the top the app sets without a text (an update of
// its own), and then a new text that differs only at its end, without folds or
// a line at the top, in a `batch`: the props of two updates are never one, so
// the new text keeps the scroll and the folds the editor has, not those of
// the update before.
import { Text, View, batch, signal } from "nsh";
import { Editor, type EditorRef } from "nsh/base";

const lines = (word: string) => Array.from({ length: 100 }, (_, i) => `${word} ${i}`).join("\n");
const show = (folds: { startLine: number; endLine: number }[]) =>
  folds.length === 0 ? "none" : folds.map(f => `${f.startLine}-${f.endLine}`).join(" ");

export default function BaseEditorViewState() {
  const value = signal(lines("one"));
  const folds = signal<{ startLine: number; endLine: number }[] | undefined>([{ startLine: 52, endLine: 60 }]);
  const position = signal<{ line: number } | undefined>({ line: 50 });
  const read = signal("none");
  const reports = signal<string[]>([]);
  let editor!: EditorRef;
  return (
    <View style={{ paddingTop: 20 }}>
      <View style={{ width: 300, height: 200 }}>
        <Editor
          ref={r => (editor = r)}
          value={value()}
          folds={folds()}
          scrollPosition={position()}
          onFoldChange={e => reports.set([...reports(), show(e.folds)])}
          lineHeight={20}
          lineNumbers={false}
          readOnly
          style={{ flex: 1 }}
        />
      </View>
      <Text>{() => `${read()}`}</Text>
      <Text>{() => `Reports: ${reports().join(" | ")}`}</Text>
      <View
        testID="measure"
        style={{ height: 20 }}
        onPress={async () => {
          const top = (await editor.visibleRange()).start.line;
          read.set(`Top: ${top} Folds: ${show(await editor.folds())}`);
        }}
      />
      <View
        testID="switch"
        style={{ height: 20 }}
        onPress={() =>
          batch(() => {
            value.set(lines("two"));
            folds.set([{ startLine: 22, endLine: 30 }]);
            position.set({ line: 20 });
          })
        }
      />
      <View
        testID="reader"
        style={{ height: 20 }}
        onPress={() => {
          editor.setScrollOffset({ x: 0, y: 600 });
          editor.unfold(22);
        }}
      />
      <View
        testID="reveal"
        style={{ height: 20 }}
        onPress={async () => {
          await editor.visibleRange();
          batch(() => {
            value.set(lines("four"));
            position.set({ line: 90 });
          });
        }}
      />
      <View
        testID="stale"
        style={{ height: 20 }}
        onPress={async () => {
          await editor.visibleRange();
          batch(() => {
            folds.set([{ startLine: 10, endLine: 15 }]);
            position.set({ line: 50 });
          });
          batch(() => {
            value.set(`${lines("four")}\nfive`);
            folds.set(undefined);
            position.set(undefined);
          });
        }}
      />
      <View
        testID="switch-bare"
        style={{ height: 20 }}
        onPress={() =>
          batch(() => {
            value.set(lines("three"));
            folds.set([{ startLine: 70, endLine: 80 }]);
            position.set(undefined);
          })
        }
      />
    </View>
  );
}
