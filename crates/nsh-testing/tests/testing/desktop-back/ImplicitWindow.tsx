import { mount, signal, Text, View } from "nsh";
import { Menu, MenuItem, Popover, Select } from "nsh/base";

// Desktop app mounted without an explicit <Window> (uses the implicit main window).
function App() {
  const popoverOpen = signal(false);
  const menuOpen = signal(false);
  const focused = signal("");
  const stop = (name: string) => (
    <View focusable onFocus={() => focused.set(name)} style={{ width: 120, height: 30 }}>
      <Text>{name}</Text>
    </View>
  );
  return (
    <View style={{ flex: 1, padding: 10 }}>
      <Text>{`Focus: ${focused()}`}</Text>
      {stop("popover")}
      <Popover
        open={popoverOpen()}
        onOpenChange={(e) => popoverOpen.set(e.open)}
        trigger={
          <View testID="open-popover" style={{ width: 120, height: 30 }}>
            <Text>Open popover</Text>
          </View>
        }
      >
        <Text>Popover body</Text>
      </Popover>
      {stop("menu")}
      <Menu
        open={menuOpen()}
        onOpenChange={(e) => menuOpen.set(e.open)}
        trigger={
          <View testID="open-menu" style={{ width: 120, height: 30 }}>
            <Text>Open menu</Text>
          </View>
        }
      >
        <MenuItem>
          <Text>Menu action</Text>
        </MenuItem>
      </Menu>
      {stop("select")}
      <Select
        items={[{ value: "a", title: "Alpha" }]}
        trigger={
          <View testID="open-select" style={{ width: 120, height: 30 }}>
            <Text>Open select</Text>
          </View>
        }
      />
      {stop("end")}
    </View>
  );
}

mount(App);
