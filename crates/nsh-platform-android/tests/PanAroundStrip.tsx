import { mount, Scroll, signal, Text, View } from "nsh";

// A page that pans sideways (`panActivation`) around a strip of cards that
// scrolls the same way.
function App() {
  const offset = signal(0);
  const panned = signal(false);
  return (
    <View
      style={{ flex: 1, paddingTop: 80 }}
      panActivation={{ activeOffsetX: 9, failOffsetY: 9 }}
      onResponderMove={() => panned.set(true)}
    >
      <Text>{offset() > 0 ? "strip: scrolled" : "strip: at start"}</Text>
      <Text>{`view: ${panned() ? "panned" : "still"}`}</Text>
      <Scroll horizontal style={{ height: 120, flexGrow: 0 }} onScroll={(e) => offset.set(e.offset.x)}>
        {Array.from({ length: 20 }, (_, i) => (
          <View testID={`card-${i + 1}`} style={{ width: 120, height: 100, margin: 8 }}>
            <Text>{`Card ${i + 1}`}</Text>
          </View>
        ))}
      </Scroll>
    </View>
  );
}

mount(App);
