// A case of the API's test suite (docs/dev/compatibility.md): an `Overlay` on
// a desktop that passes secondary clicks outside it on to the view under the
// pointer (`passSecondaryPress`), which opens its menu as the overlay hears
// the press. Its script checks each.
import { Overlay, Text, View, signal } from "nsh";

function App() {
  const outside = signal("Outside: none");
  const row = signal("PassedRow: none");
  return (
    <View style={{ flex: 1, paddingTop: 300, paddingLeft: 20, gap: 8 }}>
      <Overlay
        passSecondaryPress
        onPressOutside={() => outside.set("Outside: heard")}
        style={{ width: 0, height: 0 }}
      />
      <Text>{outside()}</Text>
      <Text>{row()}</Text>
      <View testID="passed-row" onContextMenu={() => row.set("PassedRow: menu")} style={{ height: 30 }}>
        <Text>Row</Text>
      </View>
    </View>
  );
}

export default App;
