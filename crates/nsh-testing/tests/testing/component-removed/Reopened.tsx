import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { Menu, MenuItem } from "nsh/base";

// A menu whose items the app shows while it is open. On its way out it keeps
// them, and opened again before it is gone, it gets new ones.
const open = signal(false);
const picked = signal("none");

function App() {
  return (
    <View style={{ flex: 1 }}>
      <Menu
        onOpenChange={(e) => open.set(e.open)}
        popupStyle={{ transitionProperty: "opacity", transitionDuration: 300 }}
        popupEndingStyle={{ opacity: 0 }}
        trigger={
          <View testID="menu" role="button" focusable style={{ height: 40 }}>
            <Text>menu</Text>
          </View>
        }
      >
        {open()
          ? ["first", "middle", "last"].map((name) => (
              <MenuItem key={name} onSelect={() => picked.set(name)}>
                <Text>{`item ${name}`}</Text>
              </MenuItem>
            ))
          : null}
      </Menu>
      <Text>{`Picked: ${picked()}`}</Text>
    </View>
  );
}

mount(() => <Window id="main">{App}</Window>);
