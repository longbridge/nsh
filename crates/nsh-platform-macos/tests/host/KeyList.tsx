// A horizontal list laid out from right to left: it starts at its right end,
// and the rest of it is on the left.
import { List, mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";

const items = Array.from({ length: 30 }, (_, i) => i);

function App() {
  const at = signal(0);
  return (
    <View style={{ flex: 1, direction: "rtl" }}>
      <List
        testID="list"
        each={items}
        horizontal
        estimatedItemSize={100}
        style={{ height: 160 }}
        onScroll={(e) => at.set(Math.round(e.offset.x))}
      >
        {(item) => (
          <View style={{ width: 100, height: 160 }}>
            <Text>{`Item ${item()}`}</Text>
          </View>
        )}
      </List>
      <Text>{`at ${at()}`}</Text>
    </View>
  );
}

mount(() => <Window id="main" title="Key list">{() => <App />}</Window>);
