// A case of the API's test suite (docs/dev/compatibility.md): `nsh/mobile`'s
// `ScreenOrientation`, each call going through (the headless runtime has no
// screen to turn), and a name it does not know refused with a TypeError. Its
// script checks each.
import { Text, View, signal } from "nsh";
import { ScreenOrientation } from "nsh/mobile";

function App() {
  const calls = signal("not called");
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <Text>{`Orientation: ${calls()}`}</Text>
      <View
        testID="turn"
        onPress={() => {
          ScreenOrientation.lock(["landscape"]);
          ScreenOrientation.lock(["portrait", "landscape-left", "landscape-right"]);
          ScreenOrientation.lock([]);
          ScreenOrientation.unlock();
          ScreenOrientation.unlock();
          try {
            ScreenOrientation.lock(["sideways" as never]);
            calls.set("accepted sideways");
          } catch (e) {
            calls.set(`done, sideways refused: ${(e as Error).name}`);
          }
        }}
      >
        <Text>Turn it</Text>
      </View>
    </View>
  );
}

export default App;
