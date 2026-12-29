import { mount, signal, Text, View } from "nsh";

// What a view drawn at half its size hears of a finger and of a mouse: where they are in it, transforms undone.
const touched = signal("");
const pressed = signal("");
const moved = signal("");
const turned = signal("");
const asked = signal("");
const at = (x: number, y: number) => `${Math.round(x)},${Math.round(y)}`;

mount(() => (
  <View style={{ flex: 1, paddingTop: 40, paddingLeft: 40 }}>
    <View
      testID="half"
      style={{ width: 200, height: 200, backgroundColor: "#8ab4f8", transform: [{ scale: 0.5 }] }}
      onTouchStart={(e) => touched.set(at(e.nativeEvent.locationX, e.nativeEvent.locationY))}
      onPress={(e) => pressed.set(at(e.position.x, e.position.y))}
      onMouseMove={(e) => moved.set(`${at(e.position.x, e.position.y)} page ${at(e.pagePosition.x, e.pagePosition.y)}`)}
      onWheel={(e) => turned.set(at(e.position.x, e.position.y))}
      onContextMenu={(e) => asked.set(at(e.position.x, e.position.y))}
    />
    {/* What the test aims at: the middle is (120, 120) of the page, and 60, 60 in the view under it. */}
    <View testID="spot" style={{ pointerEvents: "none", position: "absolute", left: 110, top: 110, width: 20, height: 20 }} />
    <Text>{`touch ${touched()}`}</Text>
    <Text>{`press ${pressed()}`}</Text>
    <Text>{`move ${moved()}`}</Text>
    <Text>{`wheel ${turned()}`}</Text>
    <Text>{`menu ${asked()}`}</Text>
  </View>
));
