import { mount, Scroll, signal, Text, View } from "nsh";

// A page that pans sideways on its own (`onPanStart`) and lets the finger go
// further down than sideways first, around a vertical list.
function App() {
  const offset = signal(0);
  const panned = signal(false);
  return (
    <View
      style={{ flex: 1, paddingTop: 80 }}
      panActivation={{ activeOffsetX: 6, failOffsetY: 40 }}
      onTouchStart={() => {}}
      onPanStart={() => panned.set(true)}
    >
      <Text>{offset() > 0 ? "list: scrolled" : "list: at top"}</Text>
      <Text>{`view: ${panned() ? "panned" : "still"}`}</Text>
      <Scroll style={{ flex: 1 }} onScroll={(e) => offset.set(e.offset.y)}>
        {Array.from({ length: 60 }, (_, i) => (
          <View testID={`row-${i + 1}`} style={{ height: 60, paddingHorizontal: 16 }}>
            <Text>{`Row ${i + 1}`}</Text>
          </View>
        ))}
      </Scroll>
    </View>
  );
}

mount(App);
