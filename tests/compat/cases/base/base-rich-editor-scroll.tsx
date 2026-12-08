// The scroll event reports where the document is scrolled, the content's
// size and the viewport's; the ref reads the offset (`scrollOffset`),
// scrolls to one (`setScrollOffset`) and reveals a document position
// without moving the selection (`revealPosition`).
import { Text, View, signal } from "nsh";
import { RichEditor, createRichEditor, type RichEditorRef } from "nsh/base";

export default function App() {
  const lines = Array.from({ length: 100 }, (_, i) => `Line ${String(i).padStart(2, "0")}`);
  const editor = createRichEditor({ content: lines.join("\n\n"), format: "markdown" });
  const at = signal("At: -");
  const extent = signal("Extent: -");
  const viewport = signal("Viewport: -");
  const read = signal("Read: -");
  const moved = signal("Moved: -");
  let scroller!: RichEditorRef;
  return (
    <View style={{ flex: 1, paddingTop: 60 }}>
      <View testID="scroll-to" onPress={() => scroller.setScrollOffset({ x: 0, y: 300 })}>
        <Text>ScrollTo</Text>
      </View>
      <View testID="scroll-read" onPress={async () => read.set(`Read: ${(await scroller.scrollOffset()).y}`)}>
        <Text>ReadOffset</Text>
      </View>
      {/* The 61st paragraph starts at 540: 60 blocks of "Line NN" (9 each). */}
      <View testID="scroll-reveal" onPress={() => scroller.revealPosition(540, false)}>
        <Text>Reveal</Text>
      </View>
      <View testID="scroll-reveal-check" onPress={async () => moved.set(`Moved: ${(await scroller.scrollOffset()).y > 300}`)}>
        <Text>CheckReveal</Text>
      </View>
      <RichEditor
        ref={r => (scroller = r)}
        editor={editor}
        style={{ width: 360, height: 120, flexShrink: 0 }}
        onScroll={({ offset, contentSize, size }) => {
          at.set(`At: ${offset.y}`);
          extent.set(`Extent: ${contentSize.height > 120} ${contentSize.width === size.width}`);
          viewport.set(`Viewport: ${size.width} ${size.height}`);
        }}
      />
      <Text>{at()}</Text>
      <Text>{extent()}</Text>
      <Text>{viewport()}</Text>
      <Text>{read()}</Text>
      <Text>{moved()}</Text>
    </View>
  );
}
