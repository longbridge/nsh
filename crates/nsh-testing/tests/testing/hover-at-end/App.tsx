import { host, List, mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";

// A list whose rows show a button only while the mouse is over them, as a
// chat's messages show their actions. A row is so small that the middle of
// the first and of the last one lies in the outer tenth of the list, which a
// test scrolls its targets out of. `host.params` says how the list runs and
// whether it opens at its end.
const rows = Array.from({ length: 30 }, (_, i) => i);
const horizontal = host.params.horizontal === true;
const pressed = signal("none");

function App() {
  return (
    <View style={{ flex: 1 }}>
      <Text>{`Pressed: ${pressed()}`}</Text>
      <List
        each={rows}
        horizontal={horizontal}
        inverted={host.params.inverted === true}
        initialScrollAtEnd={host.params.end === true}
        estimatedItemSize={horizontal ? 60 : 40}
        style={{ flex: 1, direction: host.params.rtl === true ? "rtl" : "ltr" }}
      >
        {(i) => {
          const hovered = signal(false);
          return (
            <View
              testID={`row-${i()}`}
              onMouseEnter={() => hovered.set(true)}
              onMouseLeave={() => hovered.set(false)}
              style={horizontal ? { width: 60, height: 80 } : { flexDirection: "row", height: 40 }}
            >
              <Text>{`${i()}`}</Text>
              <If when={hovered()}>
                <View role="button" accessibilityLabel="Reply" onPress={() => pressed.set(`row ${i()}`)}>
                  <Text>Reply</Text>
                </View>
              </If>
            </View>
          );
        }}
      </List>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
