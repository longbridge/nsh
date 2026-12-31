// A case of the API's test suite (docs/dev/compatibility.md): `nsh/mobile`'s
// `setSupportedOrientations`, every name going through (the headless runtime
// has no screen to turn), `[]` giving the orientations back, and what is no
// list of them refused with a TypeError. Its script checks each.
import { Text, View, signal } from "nsh";
import { setSupportedOrientations } from "nsh/mobile";

function App() {
  const calls = signal("not called");
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <Text>{`Orientations: ${calls()}`}</Text>
      <View
        testID="set"
        onPress={() => {
          setSupportedOrientations(["landscape"]);
          setSupportedOrientations(["portrait", "portrait-upside-down", "landscape-left", "landscape-right"]);
          setSupportedOrientations([]);
          try {
            setSupportedOrientations(["sideways" as never]);
            calls.set("accepted sideways");
          } catch (e) {
            calls.set(`done, sideways refused: ${(e as Error).name}`);
          }
        }}
      >
        <Text>Set them</Text>
      </View>
    </View>
  );
}

export default App;
