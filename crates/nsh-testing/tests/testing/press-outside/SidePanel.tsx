import { mount, Overlay, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";

/** A panel beside a list the user keeps working with: an overlay with no
 * size tells it of presses outside, and passes secondary clicks on to the
 * rows of the list and of the panel. */
function SidePanel() {
  const passes = signal(true);
  const outside = signal(0);
  const menus = signal("");
  return (
    <View style={{ flex: 1, padding: 10 }}>
      <Overlay
        style={{ width: 0, height: 0 }}
        passSecondaryPress={passes()}
        onPressOutside={() => outside.set(outside() + 1)}
      />
      {["list", "panel"].map((name) => (
        <View
          testID={name}
          style={{ width: 100, height: 28 }}
          onContextMenu={() => menus.set(`${menus()}${name} `)}
        >
          <Text>{name}</Text>
        </View>
      ))}
      <View testID="keep" onPress={() => passes.set(false)} style={{ height: 28 }}>
        <Text>Keep</Text>
      </View>
      <Text>{`Outside: ${outside()}`}</Text>
      <Text>{`Menus: ${menus()}.`}</Text>
    </View>
  );
}

mount(() => <Window id="main">{SidePanel}</Window>);
