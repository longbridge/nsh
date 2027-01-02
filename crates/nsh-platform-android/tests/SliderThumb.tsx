import { mount, signal, Text, View } from "nsh";
import { Slider } from "nsh/base";

/** A slider with a 40 pt thumb on a track of 2 pt, over a view that takes
 * presses. The thumb is centered on its value by a translation, so nearly all
 * of it lies outside the track. The marks show where to touch and take no
 * touches. */
function App() {
  const value = signal(50);
  const under = signal(0);
  const mark = { pointerEvents: "none", position: "absolute", width: 4, height: 4, backgroundColor: "#ffffff" } as const;
  return (
    <View style={{ flex: 1, padding: 24, paddingTop: 64, gap: 24, backgroundColor: "#ffffff" }}>
      <Text>{`value=${value()} under=${under()}`}</Text>
      <View
        onPress={() => under.set(under() + 1)}
        style={{ width: 200, height: 120, justifyContent: "center", backgroundColor: "#eeeeee" }}
      >
        <Slider
          value={value()}
          onChange={({ value: next }) => value.set(next as number)}
          accessibilityLabel="Level"
          trackStyle={{ height: 2, backgroundColor: "#999999" }}
          thumbStyle={{ width: 40, height: 40, borderRadius: 20, backgroundColor: "#cc3333" }}
        />
        <View testID="upper" style={{ ...mark, left: 98, top: 46 }} />
        <View testID="lower" style={{ ...mark, left: 98, top: 70 }} />
      </View>
    </View>
  );
}

mount(() => <App />);
