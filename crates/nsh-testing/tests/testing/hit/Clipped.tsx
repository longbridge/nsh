import { mount, Text, View } from "nsh";

mount(() => (
  <View style={{ flex: 1 }}>
    <View style={{ flexDirection: "row", overflow: "hidden" }}>
      <View style={{ width: 400, flexShrink: 0 }} />
      <View
        accessibilityLabel="Increase depth"
        onPress={() => {}}
        style={{ width: 60, height: 36, flexShrink: 0 }}
      >
        <Text>+</Text>
      </View>
    </View>
    <View testID="tools" style={{ width: 100, height: 44, overflow: "hidden" }}>
      <View testID="more" onPress={() => {}} style={{ left: 120, width: 40, height: 36 }} />
    </View>
    <Text style={{ left: 400 }}>Dead</Text>
    <View testID="hold" onLongPress={() => {}} style={{ left: 400, width: 60, height: 36 }} />
    {[false, true].map((disabled) => (
      <View testID={disabled ? "locked" : "select"} accessibilityState={{ disabled }} style={{ left: 400 }}>
        <View role="combobox" onPress={() => {}} style={{ width: 60, height: 36 }} />
      </View>
    ))}
  </View>
));
