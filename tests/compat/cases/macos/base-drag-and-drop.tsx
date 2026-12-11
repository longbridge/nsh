// A case of the API's test suite (docs/dev/compatibility.md): `Draggable`
// and `DropTarget` of `nsh/base` on a desktop. A drag of the source past
// the slop carries its value to the target under the pointer whose
// `canDrop` takes it (`onDragEnter`, `onDragOver`, `onDrop`, and the
// `data-drag-over` flag meanwhile); a target that refuses it hears
// nothing, and a click is still a press. `renderPreview` follows the
// pointer. (Escape's cancel is checked by `nsh-base`'s and the gallery's
// tests.)
import { Text, View, signal } from "nsh";
import { Draggable, DropTarget } from "nsh/base";

function App() {
  const log = signal("");
  const say = (s: string) => log.set(log() ? `${log()} ${s}` : s);
  return (
    <View style={{ flex: 1, paddingTop: 20 }}>
      <Draggable
        testID="source"
        value={{ id: 7 }}
        renderPreview={(v) => <Text>{`Preview ${(v as { id: number }).id}`}</Text>}
        onDragStart={() => say("start")}
        onDragEnd={({ dropped }) => say(`end:${dropped}`)}
        style={{ height: 40 }}
      >
        <View testID="press" onPress={() => say("press")} style={{ height: 40 }}>
          <Text>Source</Text>
        </View>
      </Draggable>
      <DropTarget
        testID="takes"
        canDrop={(v) => (v as { id: number }).id === 7}
        onDragEnter={() => say("enter")}
        onDragOver={({ y, height }) => say(y < height / 2 ? "top" : "bottom")}
        onDragLeave={() => say("leave")}
        onDrop={({ value }) => say(`drop:${(value as { id: number }).id}`)}
        class="data-drag-over:bg-[#ff0000]"
        style={{ height: 100 }}
      >
        <Text>Takes</Text>
      </DropTarget>
      <DropTarget testID="refuses" canDrop={() => false} onDragEnter={() => say("wrong")} style={{ height: 100 }}>
        <Text>Refuses</Text>
      </DropTarget>
      <Text>{`Log: ${log()}`}</Text>
    </View>
  );
}

export default App;
