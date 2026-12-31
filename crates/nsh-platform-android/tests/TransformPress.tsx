import { mount, signal, Text, View } from "nsh";

// Views that draw away from their layout: a press must land on what is drawn.
const last = signal("none");
const box = { width: 160, height: 80, backgroundColor: "#8ab4f8" } as const;

mount(() => (
  <View style={{ flex: 1, paddingTop: 40, paddingLeft: 100 }} onPress={() => last.set("page")}>
    <View testID="small" style={{ ...box, transform: [{ scale: 0.4 }] }} onPress={() => last.set("small")} />
    <View testID="turned" style={{ ...box, transform: [{ rotate: "180deg" }] }} onPress={() => last.set("turned")} />
    <View style={{ transform: [{ scale: 0.4 }] }}>
      <View testID="inside" style={box} onPress={() => last.set("inside")}>
        <Text>words</Text>
      </View>
    </View>
    <Text>{`last: ${last()}`}</Text>
  </View>
));
