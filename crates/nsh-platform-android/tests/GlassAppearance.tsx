import { mount, setColorScheme, signal, View } from "nsh";

const clear = signal(false);

function App() {
  return (
    <View testID="root" style={{ flex: 1, paddingTop: 64, gap: 16, backgroundColor: "#000000" }}>
      <View testID="dark" style={{ height: 48 }} onPress={() => setColorScheme("dark")} />
      <View testID="light" style={{ height: 48 }} onPress={() => setColorScheme("light")} />
      <View testID="swap" style={{ height: 48 }} onPress={() => clear.set(!clear())} />
      <View style={{ flexDirection: "row", alignItems: "center", gap: 16 }}>
        <View testID="regular" style={{ width: 96, height: 56, borderRadius: 28, glassEffect: "regular" }} />
        <View testID="clear" style={{ width: 96, height: 56, borderRadius: 28, glassEffect: "clear" }} />
        <View style={{ padding: 20, backgroundColor: "#a0a0a0" }}>
          <View testID="clearOnGray" style={{ width: 96, height: 56, borderRadius: 28, glassEffect: "clear" }} />
        </View>
      </View>
      <View style={{ flexDirection: "row", gap: 16 }}>
        <View testID="blueOnClear" style={{ width: 96, height: 56, borderRadius: 28, glassEffect: "clear", glassTintColor: "rgba(59, 130, 246, 0.5)" }} />
        <View testID="whiteOnClear" style={{ width: 96, height: 56, borderRadius: 28, glassEffect: "clear", glassTintColor: "rgba(255, 255, 255, 0.5)" }} />
      </View>
      <View style={{ padding: 20, backgroundColor: "#a0a0a0" }}>
        <View testID="swapped" style={{ width: 96, height: 56, borderRadius: 28, glassEffect: clear() ? "clear" : "regular" }} />
      </View>
    </View>
  );
}

mount(App);
