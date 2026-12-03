// A case of the API's test suite (docs/dev/compatibility.md): `Overlay`'s
// `beyondWindow`, an overlay that may reach past its window on a desktop
// that shows overlays so. Where no platform gives the window such a room
// (this run), it is placed in the root view as any overlay: against its
// anchor, below it.
import { Overlay, Text, View, type ViewRef, signal } from "nsh";

function App() {
  const placed = signal("none");
  let anchor: ViewRef | undefined;
  return (
    <View style={{ flex: 1, paddingTop: 100, paddingLeft: 40 }}>
      <View ref={anchor} testID="beyond-anchor" style={{ width: 60, height: 20 }} />
      <Overlay
        testID="beyond"
        anchor={anchor}
        align="start"
        beyondWindow
        onPosition={(e) => placed.set(`Beyond placed ${e.placement}`)}
        style={{ width: 50, height: 10 }}
      >
        <Text>BeyondContent</Text>
      </Overlay>
      <Text>{placed()}</Text>
    </View>
  );
}

export default App;
