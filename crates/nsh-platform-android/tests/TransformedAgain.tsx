import { mount, signal, Text, View } from "nsh";

// A view inside one that is scaled and put back: at once, and in a transition. Where a finger is in it follows.
const touched = signal("");
const scale = signal(1);
const slow = signal(false);
const at = (x: number, y: number) => `${Math.round(x)},${Math.round(y)}`;

mount(() => (
  <View style={{ flex: 1, paddingTop: 40, paddingLeft: 40 }}>
    <View
      style={{
        width: 200,
        height: 200,
        transformOrigin: "0% 0%",
        transform: [{ scale: scale() }],
        transitionProperty: slow() ? "transform" : "none",
        transitionDuration: 100,
      }}
    >
      <View
        testID="inside"
        onPress={() => {}}
        style={{ width: 200, height: 200, backgroundColor: "#8ab4f8" }}
        onTouchStart={(e) => touched.set(at(e.nativeEvent.locationX, e.nativeEvent.locationY))}
      />
    </View>
    <View testID="half" onPress={() => scale.set(0.5)} style={{ width: 100, height: 40 }}><Text>half</Text></View>
    <View testID="full" onPress={() => scale.set(1)} style={{ width: 100, height: 40 }}><Text>full</Text></View>
    <View testID="slow" onPress={() => slow.set(true)} style={{ width: 100, height: 40 }}><Text>slow</Text></View>
    <Text>{`scale ${scale()} slow ${slow()}`}</Text>
    <Text>{`touch ${touched()}`}</Text>
  </View>
));
