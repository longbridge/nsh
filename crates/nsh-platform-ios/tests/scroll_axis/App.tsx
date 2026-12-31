import { List, type ListRef, mount, Scroll, type ScrollRef, signal, Text, View } from "nsh";

const rows = Array.from({ length: 20 }, (_, i) => i);
// Beside the content of both.
const room = signal(0);

function App() {
  let strip!: ScrollRef;
  let list!: ListRef;
  const go = () => {
    strip.scrollTo({ x: 80, animated: false });
    list.scrollToIndex({ index: 5, animated: false });
  };
  return (
    <View style={{ padding: 40, gap: 8 }}>
      <Text onPress={go} style={{ height: 40 }}>
        Go
      </Text>
      <Text onPress={() => room.set(10)} style={{ height: 40 }}>
        Grow
      </Text>
      <Scroll
        ref={strip}
        testID="strip"
        horizontal
        contentInset={{ top: 16 + room(), left: 24 }}
        style={{ width: 200, height: 160, backgroundColor: "#ccc" }}
      >
        <View testID="cards" style={{ width: 640, height: 80, backgroundColor: "#fc0" }} />
      </Scroll>
      <List
        ref={list}
        testID="list"
        each={rows}
        contentInset={{ top: 16, left: 24 + room() }}
        style={{ width: 200, height: 160, backgroundColor: "#ccc" }}
      >
        {(row) => (
          <View testID={`row ${row()}`} style={{ height: 40, backgroundColor: "#fc0" }}>
            <Text>{`Row ${row()}`}</Text>
          </View>
        )}
      </List>
    </View>
  );
}

mount(() => <App />);
