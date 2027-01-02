import { mount, Scroll, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import {
  RichEditor, StarterKit, chain, createRichEditor, defineExtension, focus, insertContent, scrollIntoView,
  setNodeAttribute, type RichNodeViewProps,
} from "nsh/base";

// Cards as high as their node says, in an editor that scrolls itself
// ("own") and in one as high as its text, in a page that scrolls ("page").
const card = (height: number) => ({ type: "card", attrs: { height } });
const paragraph = (text: string) => ({ type: "paragraph", content: [{ type: "text", text }] });

const Card = defineExtension({
  name: "card",
  node: { group: "block", atom: true, attrs: { height: { default: 0 } } },
  addNodeView: () => (props: RichNodeViewProps) => <View style={{ height: Number(props.node.attrs.height) }} />,
});

function App() {
  const editors = ["own", "page"].map((name) => {
    const lines = Array.from({ length: 9 }, (_, i) => paragraph(`${name} ${i}`));
    const editor = createRichEditor({
      extensions: [StarterKit, Card],
      doc: { type: "doc", content: [card(20), ...lines] },
    });
    const insert = () =>
      editor.run(chain([focus("end"), insertContent([card(120), paragraph(`after ${name}`)]), scrollIntoView()]));
    const grow = () => editor.run(chain([setNodeAttribute(0, "height", 90), scrollIntoView()]));
    return { name, editor, insert, grow };
  });
  return (
    <View class="flex-1 pt-16">
      {editors.map(({ name, insert, grow }) => (
        <View>
          <Text testID={`insert-${name}`} onPress={insert}>Insert</Text>
          <Text testID={`grow-${name}`} onPress={grow}>Grow</Text>
        </View>
      ))}
      <RichEditor editor={editors[0]!.editor} class="h-40" />
      <Scroll class="h-40 flex-none">
        <RichEditor editor={editors[1]!.editor} />
      </Scroll>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
