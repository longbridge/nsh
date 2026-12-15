import { mount, signal, Text, View } from "nsh";
import { BackHandler } from "nsh/mobile";

// A tab strip: a middle click closes a tab, the mouse's side buttons move
// through what was shown, and a plain press selects.
function App() {
  const heard = signal("none");
  const outer = signal("none");
  const pressed = signal(0);
  const backs = signal(0);
  BackHandler.on("press", () => {
    backs.update((n) => n + 1);
    return true;
  });
  return (
    <View
      style={{ flex: 1 }}
      onMouseUp={(e) => outer.set(e.button ?? "none")}
    >
      <View
        testID="tab"
        onPress={() => pressed.update((n) => n + 1)}
        onMouseUp={(e) => heard.set(`${e.button} ${e.position.x} ${e.position.y}`)}
        style={{ width: 120, height: 40 }}
      >
        <Text>Tab</Text>
      </View>
      <Text>{`Heard: ${heard()}`}</Text>
      <Text>{`Outer: ${outer()}`}</Text>
      <Text>{`Pressed: ${pressed()}`}</Text>
      <Text>{`Backs: ${backs()}`}</Text>
    </View>
  );
}

mount(App);
