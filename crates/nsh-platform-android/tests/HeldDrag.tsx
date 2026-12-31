// What shows only while a finger is down: a chart's crosshair and readout, which follow the finger and leave with it,
// and a card that a long press picks up.
import { mount, signal, Text, View } from "nsh";

const at = signal<number | undefined>(undefined);
const card = signal("resting");

mount(() => (
  <View testID="root" style={{ flex: 1, paddingTop: 60, alignItems: "center", gap: 24, backgroundColor: "#ffffff" }}>
    <Text testID="readout">{at() === undefined ? "no reading" : `reading ${Math.round(at()!)}`}</Text>
    <View
      testID="chart"
      onStartShouldSetResponder={() => true}
      onResponderGrant={(e) => at.set(e.locationX)}
      onResponderMove={(e) => at.set(e.locationX)}
      onResponderRelease={() => at.set(undefined)}
      onResponderTerminate={() => at.set(undefined)}
      style={{ width: 300, height: 160, backgroundColor: "#0000ff" }}
    >
      <View
        testID="crosshair"
        style={{
          position: "absolute", left: (at() ?? 0) - 10, top: 0, width: 20, height: 160, pointerEvents: "none",
          backgroundColor: "#ff0000", opacity: at() === undefined ? 0 : 1,
        }}
      />
    </View>
    <View
      testID="card"
      onPress={() => card.set("pressed")}
      onLongPress={() => card.set("picked up")}
      delayLongPress={500}
      style={{ width: 300, height: 80, backgroundColor: "#00ff00" }}
    />
    <Text testID="state">{card()}</Text>
  </View>
));
