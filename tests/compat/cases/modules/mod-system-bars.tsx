// A case of the API's test suite (docs/dev/compatibility.md): `nsh/mobile`'s
// `SystemBars`, each call going through (the headless runtime has no bars).
import { Text, View, signal } from "nsh";
import { SystemBars } from "nsh/mobile";

function App() {
  const calls = signal("not called");
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <Text>{`System bars: ${calls()}`}</Text>
      <View
        testID="bars"
        onPress={() => {
          SystemBars.hide();
          SystemBars.hide();
          SystemBars.show();
          SystemBars.show();
          calls.set("done");
        }}
      >
        <Text>Hide them</Text>
      </View>
    </View>
  );
}

export default App;
