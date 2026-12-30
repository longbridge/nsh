import { List, type ListRef, mount, signal, Text, View } from "nsh";

/** A chat at its end over a bar that comes and goes. "Show" scrolls to its
 * last row, which is where it is asked for already; "Send" adds a row and
 * scrolls there. */
function App() {
  const rows = signal(Array.from({ length: 40 }, (_, i) => `Row ${i + 1}`));
  const bar = signal(false);
  let list: ListRef | undefined;
  const add = () => rows.update((all) => [...all, `Row ${all.length + 1}`]);
  const show = () => list?.scrollToIndex({ index: rows().length - 1, viewOffset: 350, animated: true });
  return (
    <View style={{ flex: 1, paddingTop: 80 }}>
      <Text onPress={show}>Show</Text>
      <Text onPress={() => bar.update((shown) => !shown)}>Bar</Text>
      <Text onPress={add}>Add</Text>
      <Text
        onPress={() => {
          add();
          show();
        }}
      >
        Send
      </Text>
      <List
        ref={(r) => (list = r)}
        testID="list"
        each={rows()}
        keyExtractor={(row) => row}
        estimatedItemSize={50}
        alignment="bottom"
        style={{ height: bar() ? 332 : 400 }}
        maintainVisibleContentPosition={{ autoscrollToBottomThreshold: 40 }}
      >
        {(row) => <Text style={{ height: 50 }}>{row()}</Text>}
      </List>
    </View>
  );
}

mount(() => <App />);
