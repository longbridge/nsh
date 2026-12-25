// A case of the API's test suite (docs/dev/compatibility.md): whether the
// device folds (`platform.foldable`), which the headless backend, as every
// platform but Android, reports as `false`, choosing a layout as an app does.
import { platform, Text, View } from "nsh";

function App() {
  const folds: boolean = platform.foldable;
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <Text>{`Folds: ${folds}`}</Text>
      <Text>{folds && platform.idiom === "pad" ? "Two panes" : "One pane"}</Text>
    </View>
  );
}

export default App;
