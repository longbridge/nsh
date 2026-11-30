import { mount, signal, Scroll, Text, View } from "nsh";
import { Window } from "nsh/desktop";

// Plain texts shown as leaves (#2066): transform, opacity, hidden, scroll,
// selection, hit testing.
function App() {
  const n = signal(0);
  return (
    <View style={{ flex: 1, padding: 20, gap: 14 }}>
      <View testID="tap" onPress={() => n.set(n() + 1)} style={{ padding: 8, backgroundColor: "#dde4ff", alignSelf: "flex-start" }}>
        <Text>Tap me</Text>
      </View>
      <Text>{() => `pressed ${n()}`}</Text>
      <View style={{ height: 40, justifyContent: "center", paddingLeft: 40 }}>
        <Text style={{ transform: [{ rotate: "15deg" }, { scale: 1.5 }], alignSelf: "flex-start" }}>Rotated scaled</Text>
      </View>
      <View>
        <Text style={{ opacity: 0.3 }}>Faint text (opacity 0.3)</Text>
      </View>
      <View style={{ flexDirection: "row", gap: 8 }}>
        <Text style={{ visibility: "hidden" }}>HIDDEN SHOULD NOT SHOW</Text>
        <Text>after hidden</Text>
      </View>
      <Scroll testID="list" style={{ height: 120, backgroundColor: "#f3f3f3" }}>
        <View>
          {Array.from({ length: 40 }, (_, i) => (
            <Text>Line {i}</Text>
          ))}
        </View>
      </Scroll>
      <View testID="sel" selectable style={{ alignSelf: "flex-start" }}>
        <Text>Selectable first line of text</Text>
        <Text>Selectable second line</Text>
      </View>
    </View>
  );
}

mount(() => <Window id="main">{() => <App />}</Window>);
