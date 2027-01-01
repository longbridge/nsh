import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { Input, Menu, MenuItem } from "nsh/base";

// A menu with a filter, whose items the app loads each time it opens.
const names = signal<string[]>([]);
const filter = signal("");

function load() {
  names.set([]);
  setTimeout(() => names.set(["first", "last"]), 500);
}

function App() {
  return (
    <View style={{ flex: 1 }}>
      <Menu
        onOpenChange={(e) => e.open && load()}
        popupStyle={{ transitionProperty: "opacity", transitionDuration: 300 }}
        popupEndingStyle={{ opacity: 0 }}
        trigger={
          <View testID="menu" role="button" focusable style={{ height: 40 }}>
            <Text>menu</Text>
          </View>
        }
      >
        <Input
          testID="filter"
          style={{ width: 120, height: 28 }}
          value={filter()}
          onChange={({ value }) => filter.set(value)}
        />
        {names().map((name) => (
          <MenuItem>
            <Text>{`item ${name}`}</Text>
          </MenuItem>
        ))}
      </Menu>
      <Text>{`Filter: ${filter()}`}</Text>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
