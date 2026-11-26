// A case of the API's test suite (docs/dev/compatibility.md):
// `ref.measureNow()`. A press grows a view and shows another, then measures
// both before the press's turn ends, as a popup placing itself by its own
// size does; the sizes it read show as text. Its script checks them.
import { Text, View, signal } from "nsh";
import type { ViewRef } from "nsh";

function App() {
  let box: ViewRef | undefined;
  let popup: ViewRef | undefined;
  const height = signal(30);
  const open = signal(false);
  const read = signal("none");
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <View ref={(node) => (box = node)} style={{ width: 100, height: height() }} />
      <If when={open()}>
        <View ref={(node) => (popup = node)} style={{ width: 140, height: 10 }} />
      </If>
      <Text>Read: {read()}</Text>
      <View
        testID="grow"
        onPress={() => {
          height.set(80);
          open.set(true);
          const grown = box?.measureNow()?.bounds.size.height;
          const made = popup?.measureNow()?.bounds.size.width;
          read.set(`${grown} ${made}`);
        }}
      >
        <Text>Grow</Text>
      </View>
    </View>
  );
}

export default App;
