import { mount, setColorScheme, View } from "nsh";

function App() {
  return (
    <View testID="root" style={{ flex: 1, paddingTop: 64, gap: 16, backgroundColor: "#000000" }}>
      <View testID="dark" style={{ height: 48 }} onPress={() => setColorScheme("dark")} />
      <View testID="light" style={{ height: 48 }} onPress={() => setColorScheme("light")} />
      <View testID="regular" style={{ width: 200, height: 56, borderRadius: 28, glassEffect: "regular" }} />
      <View testID="clear" style={{ width: 200, height: 56, borderRadius: 28, glassEffect: "clear" }} />
    </View>
  );
}

mount(App);
