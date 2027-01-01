// A case of the API's test suite (docs/dev/compatibility.md): a view that
// listens to `onMouseDown` hears each mouse button go down, and its
// `onMouseUp` wherever it is released (desktops, the terminal and the web).
// Its script checks the platform is asked.
import { Text, View, signal } from "nsh";

function App() {
  const heard = signal("none");
  return (
    <View style={{ flex: 1, paddingTop: 64 }}>
      <View
        testID="mouse"
        style={{ height: 120, marginLeft: 20 }}
        onMouseDown={(e) => heard.set(`down ${e.button} ${e.pressedButton} at ${e.position.x},${e.pagePosition.y}`)}
        onMouseUp={(e) => heard.set(`${heard()}; up ${e.button}`)}
      />
      <Text>Heard: {heard()}</Text>
    </View>
  );
}

export default App;
