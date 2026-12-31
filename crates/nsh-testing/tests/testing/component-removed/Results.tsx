import { type Element, mount, signal, Text, View, type ViewRef } from "nsh";
import { Window } from "nsh/desktop";
import { Input, Menu, MenuItem } from "nsh/base";

// A menu with a filter over its results, all in one view the app takes out of
// the menu and puts back without making it anew.
const refs: unknown[] = [];
const shown = signal(true);
const focused = signal("none");
const fades = signal(false);
let toggle: ViewRef | undefined;
let kept: Element | undefined;

function item(name: string) {
  return (
    <View onFocusIn={() => focused.set(name)}>
      <MenuItem ref={(node) => refs.push(node)}>
        <Text>{`item ${name}`}</Text>
      </MenuItem>
    </View>
  );
}

function results() {
  return (
    <View ref={(node) => refs.push(node)}>
      {item("first")}
      {item("last")}
    </View>
  );
}

function press() {
  toggle?.focus();
  shown.set(!shown());
}

function App() {
  return (
    <View style={{ flex: 1 }}>
      <Menu
        popupStyle={fades() ? { transitionProperty: "opacity", transitionDuration: 300 } : {}}
        popupEndingStyle={fades() ? { opacity: 0 } : {}}
        trigger={
          <View testID="menu" role="button" focusable style={{ height: 40 }}>
            <Text>menu</Text>
          </View>
        }
      >
        <Input testID="filter" style={{ width: 120, height: 28 }} />
        <View
          testID="toggle"
          ref={(node) => (toggle = node)}
          focusable
          onFocusIn={() => focused.set("toggle")}
          onPress={press}
          style={{ height: 20 }}
        >
          <Text>toggle</Text>
        </View>
        <View>{shown() ? (kept ??= results()) : null}</View>
      </Menu>
      <View testID="fade" onPress={() => fades.set(true)} style={{ height: 20 }}>
        <Text>fade</Text>
      </View>
      <Text>{`Focused: ${focused()}`}</Text>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
