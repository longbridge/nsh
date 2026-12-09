// A case of the API's test suite (docs/dev/compatibility.md): `Sheet` of
// `nsh/base` with `modal={false}`, an accessory panel: no backdrop, the
// button behind it still takes presses while it shows, and it is a dialog
// named by its label. Escape closes it.
import { Text, View, signal } from "nsh";
import { Sheet } from "nsh/base";

export default function App() {
  const open = signal(true);
  const presses = signal(0);
  return (
    <View style={{ flex: 1, paddingTop: 20 }}>
      <View testID="behind" style={{ height: 44 }} onPress={() => presses.set(presses() + 1)}>
        <Text>{`Presses: ${presses()}`}</Text>
      </View>
      <Sheet
        modal={false}
        open={open()}
        accessibilityLabel="Inspector"
        onOpenChange={(e) => open.set(e.open)}
        popupStyle={{ height: 200 }}
      >
        <Text>InspectorBody</Text>
      </Sheet>
    </View>
  );
}
