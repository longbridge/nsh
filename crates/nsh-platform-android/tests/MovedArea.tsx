import { mount, signal, Text, View, type ViewStyle } from "nsh";

/** In each row a button beside its parent and, in a second parent over the
 * first, a plain view that a translation moves: over the button, or past it.
 * In the second row the area of what is in the upper parent reaches over the
 * button too, with nothing of it there; in the third one the moved view is
 * clipped to its lowest quarter; in the last two it does not show, as it or
 * its parent is transparent. */
function App() {
  const pressed = signal("none");
  const box = { position: "absolute", width: 20, height: 20 } as const;
  const row = (name: string, by: number, moved?: ViewStyle, parent?: ViewStyle) => (
    <View style={{ width: 200, height: 40 }}>
      <View style={{ ...box, backgroundColor: "#dddddd" }}>
        <View
          testID={`${name}-button`}
          onPress={() => pressed.set(name)}
          style={{ ...box, left: 60, backgroundColor: "#3366cc" }}
        />
      </View>
      <View style={{ ...box, backgroundColor: "#eeeeee", ...parent }}>
        <View testID={name} style={{ ...box, backgroundColor: "#cc3333", transform: [{ translateX: by }], ...moved }} />
      </View>
    </View>
  );
  return (
    <View style={{ flex: 1, padding: 24, paddingTop: 64, gap: 24, backgroundColor: "#ffffff" }}>
      <Text>{`Pressed: ${pressed()}`}</Text>
      {row("over", 60)}
      {row("past", 100)}
      {row("clipped", 60, { clipPath: "inset(15px 0 0 0)" })}
      {row("faded", 60, { opacity: 0 })}
      {row("faded parent", 60, {}, { opacity: 0 })}
    </View>
  );
}

mount(() => <App />);
