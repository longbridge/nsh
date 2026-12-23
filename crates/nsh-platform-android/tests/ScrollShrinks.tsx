// A list at its end whose content gets shorter while a layout animation shrinks the list too.
import { LayoutAnimation, List, mount, signal, Text, View } from "nsh";

const rows = Array.from({ length: 20 }, (_, i) => i);

function App() {
  const small = signal(false);
  const past = signal(-1);
  return (
    <View style={{ paddingTop: 40, gap: 8 }}>
      <Text>{`end=${past()}`}</Text>
      <View testID="shrink" onPress={() => {
        LayoutAnimation.configureNext(LayoutAnimation.create(200, "linear"));
        small.set(true);
      }} style={{ padding: 8, backgroundColor: "#ddd" }}>
        <Text>shrink</Text>
      </View>
      <List
        each={rows}
        style={{ height: small() ? 200 : 400 }}
        initialScrollAtEnd
        maintainVisibleContentPosition={{ autoscrollToBottomThreshold: 48 }}
        onScroll={(e) => past.set(Math.round(e.contentSize.height - e.size.height - e.offset.y))}
      >
        {(row) => <View style={{ height: row() === 19 ? (small() ? 1000 : 2000) : 50 }}><Text>{`row ${row()}`}</Text></View>}
      </List>
    </View>
  );
}

mount(() => <App />);
