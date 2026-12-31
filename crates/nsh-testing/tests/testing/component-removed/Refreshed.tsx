import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { Menu, MenuItem } from "nsh/base";

// A menu that stays open when an item is chosen, and makes its items anew.
const names = signal(["first", "middle", "last"]);
const picks = signal<string[]>([]);

function pick(name: string) {
  picks.set([...picks(), name]);
  names.set([...names()]);
}

function App() {
  return (
    <View style={{ flex: 1 }}>
      <Menu
        trigger={
          <View testID="menu" role="button" focusable style={{ height: 40 }}>
            <Text>menu</Text>
          </View>
        }
      >
        {names().map((name) => (
          <MenuItem closeOnSelect={false} onSelect={() => pick(name)}>
            <Text>{`item ${name}`}</Text>
          </MenuItem>
        ))}
      </Menu>
      <Text>{`Picks: ${picks().join(" ")}`}</Text>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
