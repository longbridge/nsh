import { ContextMenu, Input, MenuItem } from "nsh/base";
import { keyboardFrame, mount, Scroll, signal, Text, View } from "nsh";

/** A field above a scroll view that keeps the keyboard for handled taps,
 * with views that take taps and views that take only long presses: a view
 * with only `onLongPress`, one with both, a long press inside a pressable
 * row, text spans, a context menu's trigger, a disabled button and a
 * responder. */
function App() {
  const focus = signal("none");
  const presses = signal(0);
  const held = signal(0);
  const row = { height: 40, marginTop: 6, justifyContent: "center" as const, paddingHorizontal: 8, backgroundColor: "#dde6ff" };
  return (
    <View style={{ flex: 1, paddingTop: 64, paddingHorizontal: 16, backgroundColor: "#ffffff" }}>
      <Text>{keyboardFrame().height > 0 ? "keyboard:up" : "keyboard:down"}</Text>
      <Text>{`focus:${focus()}`}</Text>
      <Text>{`presses:${presses()} held:${held()}`}</Text>
      <Input
        testID="name"
        onFocus={() => focus.set("name")}
        onBlur={() => focus.set("none")}
        style={{ height: 40, padding: 8, backgroundColor: "#eeeeee" }}
      />
      <Scroll keyboardShouldPersistTaps="handled" style={{ height: 380, flexGrow: 0 }}>
        <View testID="long" onLongPress={() => held.set(held() + 1)} style={row}>
          <Text>hold me</Text>
        </View>
        <View testID="both" onPress={() => presses.set(presses() + 1)} onLongPress={() => held.set(held() + 1)} style={row}>
          <Text>press or hold me</Text>
        </View>
        <View testID="outer" onPress={() => presses.set(presses() + 1)} style={{ ...row, height: 56 }}>
          <View testID="inner" onLongPress={() => held.set(held() + 1)} style={{ height: 32, justifyContent: "center", backgroundColor: "#c4d2ff" }}>
            <Text>hold me in a pressable row</Text>
          </View>
        </View>
        <Text testID="para" style={{ marginTop: 6, lineHeight: 32 }}>
          <Text onLongPress={() => held.set(held() + 1)} style={{ color: "#3355cc" }}>
            hold-span
          </Text>
          {"   "}
          <Text onPress={() => presses.set(presses() + 1)} style={{ color: "#3355cc" }}>
            tap-span
          </Text>
        </Text>
        <ContextMenu
          trigger={
            <View testID="menu" style={row}>
              <Text>context menu</Text>
            </View>
          }
        >
          <MenuItem>
            <Text>menu-item</Text>
          </MenuItem>
        </ContextMenu>
        <View testID="disabled" role="button" disabled onPress={() => presses.set(presses() + 1)} style={row}>
          <Text>disabled</Text>
        </View>
        <View testID="responder" onStartShouldSetResponder={() => true} style={row}>
          <Text>responder</Text>
        </View>
        <View testID="blank" style={{ height: 40 }} />
      </Scroll>
    </View>
  );
}

mount(App);
