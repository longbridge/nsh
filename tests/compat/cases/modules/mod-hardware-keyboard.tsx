// A case of the API's test suite (docs/dev/compatibility.md): `nsh`'s
// `hardwareKeyboard()`, whether there is a keyboard with keys to type on. Its
// script checks the headless phone's, which has none.
import { hardwareKeyboard, Text, View } from "nsh";

function App() {
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <Text>{`Hardware keyboard: ${hardwareKeyboard()}`}</Text>
    </View>
  );
}

export default App;
