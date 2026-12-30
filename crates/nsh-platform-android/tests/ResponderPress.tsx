import { mount, signal, Text, View } from "nsh";

/** Buttons inside a view that takes the touches: once they move sideways
 * (`move`), and as the finger goes down (`start`). */
function App() {
  const log = signal("log");
  const note = (what: string) => log.set(`${log()}|${what}`);
  return (
    <View style={{ flex: 1, paddingTop: 80, gap: 40 }}>
      <Text testID="log">{log()}</Text>
      <View
        onMoveShouldSetResponder={(e) => e.nativeEvent.pageX > 0}
        onResponderRelease={() => note("move released")}
      >
        <View
          testID="move"
          onPress={() => note("move pressed")}
          onLongPress={() => note("move held")}
          style={{ height: 120, backgroundColor: "#dddddd" }}
        />
      </View>
      <View onStartShouldSetResponder={() => true} onResponderRelease={() => note("start released")}>
        <View
          testID="start"
          onPress={() => note("start pressed")}
          style={{ height: 120, backgroundColor: "#dddddd" }}
        />
      </View>
    </View>
  );
}

mount(() => <App />);
