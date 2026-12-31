import { Input } from "nsh/base";
import { List, type ListRef, mount, signal, Text, View } from "nsh";

const rows = [0, 1];

/** A list scrolled to the end of a long row, where a box with an `autoFocus`
 * input opens in view: nothing has to scroll for it. */
function App() {
  const open = signal(false);
  const focused = signal(false);
  const top = signal(0);
  let list!: ListRef;
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <View testID="scroll" onPress={() => list.scrollToOffset({ offset: 2000, animated: false })}>
        <Text>Scroll</Text>
      </View>
      <View testID="open" onPress={() => open.set(true)}>
        <Text>Open</Text>
      </View>
      <Text>{`focused:${focused()}`}</Text>
      <Text>{`top:${top()}`}</Text>
      <List
        ref={(r: ListRef) => (list = r)}
        each={rows}
        style={{ flex: 1 }}
        onScroll={(e) => top.set(Math.round(e.offset.y))}
      >
        {(row) =>
          row() === 0 ? (
            <View style={{ height: 1000 }}>
              <Text>a question</Text>
            </View>
          ) : (
            <View>
              <View style={{ height: 1100 }}>
                <Text>a long answer</Text>
              </View>
              {open() ? (
                <View style={{ padding: 8, backgroundColor: "#dce6ff" }}>
                  <Input testID="field" autoFocus onFocus={() => focused.set(true)} style={{ height: 44 }} />
                </View>
              ) : null}
              <View style={{ height: 1500 }} />
            </View>
          )
        }
      </List>
    </View>
  );
}

mount(App);
