import { Text, View, signal } from "nsh";
import { RichEditor, createRichEditor, type RichEditorRef } from "nsh/base";

const target = 352;
const lines = Array.from({ length: 400 }, (_, i) => {
  if (i === target) return "Jump target";
  if (i === target - 3) return "This paragraph wraps across many lines. ".repeat(12);
  return `Block ${i}`;
});
const pos = lines.slice(0, target).reduce((size, line) => size + line.length + 2, 0);
const blocks = lines.map((text, i) => ({
  type: i === target ? "heading" : "paragraph",
  content: [{ type: "text", text }],
}));

export default function App() {
  const editor = createRichEditor({ content: { type: "doc", content: blocks } });
  const initialSelection = editor.selection;
  const height = signal(120);
  const scroll = signal({ offset: { x: 0, y: 0 }, contentSize: { width: 0, height: 0 }, size: { width: 0, height: 0 } });
  const extentBeforeGrowth = signal(0);
  const result = signal("Waiting");
  let ref!: RichEditorRef;

  return (
    <View class="bg-background text-foreground" style={{ flex: 1, paddingTop: 64, paddingHorizontal: 12, gap: 8 }}>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 12 }}>
        <View onPress={async () => {
          const estimate = await ref.estimatedNodeRect(pos);
          const offscreen = estimate !== null && estimate.origin.x === 12 && estimate.origin.y > 4000 && estimate.size.height > 0;
          result.set(`Estimate ${offscreen && editor.nodeRect(pos) === null}`);
          const offset = await ref.scrollOffset();
          console.log(`Read offset ${offset.x},${offset.y}`);
        }}><Text>Read estimate</Text></View>
        <View onPress={() => height.set(156)}><Text>Resize editor</Text></View>
        <View onPress={() => ref.scrollTo({ x: 50, y: 96 }, false)}><Text>Restore offset</Text></View>
        <View onPress={() => ref.scrollToPos(pos, { block: "center" })}><Text>Jump to heading</Text></View>
        <View onPress={() => ref.scrollToPos(pos, { animated: false })}><Text>Nearest heading</Text></View>
        <View onPress={async () => {
          result.set("Checking heading");
          const offset = await ref.scrollOffset();
          const box = editor.nodeRect(pos) as { y: number; height: number } | null;
          const centered = box !== null && Math.abs(box.y + box.height / 2 - offset.y - scroll().size.height / 2) <= 1;
          const sameSelection = editor.selection.anchor === initialSelection.anchor && editor.selection.head === initialSelection.head;
          const visible = await ref.estimatedNodeRect(pos) === null;
          result.set(`Centered ${centered}, selection preserved ${sameSelection}, mounted ${visible}, offset matches ${offset.x === 0 && offset.y === scroll().offset.y}`);
        }}><Text>Check heading</Text></View>
        <View onPress={() => {
          extentBeforeGrowth.set(scroll().contentSize.height);
          editor.setContent({ type: "doc", content: [...blocks, ...blocks.slice(0, 40)] });
        }}><Text>Grow document</Text></View>
        <View onPress={() => ref.scrollTo({ x: 0, y: 0 }, false)}><Text>Back to top</Text></View>
        <View onPress={() => ref.setSelection(pos + 1, pos + 1)}><Text>Move caret to heading</Text></View>
      </View>
      <RichEditor
        editor={editor}
        ref={r => (ref = r)}
        style={{ width: 280, height: height(), flexShrink: 0 }}
        styles={{ content: { paddingLeft: 12, paddingTop: 16 }, nodes: { paragraph: { lineHeight: 20 }, heading: { lineHeight: 32 } } }}
        onScroll={scroll.set}
      />
      <Text>{`Offset ${Math.round(scroll().offset.y)}`}</Text>
      <Text>{`Viewport ${scroll().size.width} × ${scroll().size.height}`}</Text>
      <Text>{`Scrollable ${scroll().size.height > 0 && scroll().contentSize.height > scroll().size.height}`}</Text>
      <Text>{`Document grew ${extentBeforeGrowth() > 0 && scroll().contentSize.height > extentBeforeGrowth()}`}</Text>
      <Text>{result()}</Text>
    </View>
  );
}
