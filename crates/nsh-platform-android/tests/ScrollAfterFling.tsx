import { mount, Scroll, type ScrollRef, signal, Text, View } from "nsh";

/** A page that grows below its end, then scrolls to a place past where it
 * ended before. */
function App() {
  const grown = signal(false);
  const y = signal(0);
  const farthest = signal(0);
  let ref: ScrollRef | undefined;
  return (
    <View style={{ flex: 1, paddingTop: 64, backgroundColor: "#ffffff" }}>
      <Text>{`y:${Math.round(y())}`}</Text>
      <Text>{`farthest:${Math.round(farthest())}`}</Text>
      <View testID="grow" onPress={() => grown.set(true)} style={{ height: 44 }}>
        <Text>Grow</Text>
      </View>
      <View testID="go" onPress={() => ref?.scrollTo({ y: 900, animated: true })} style={{ height: 44 }}>
        <Text>Go</Text>
      </View>
      <Scroll
        testID="page"
        ref={(value) => {
          ref = value;
        }}
        onScroll={(e) => {
          y.set(e.offset.y);
          farthest.set(Math.max(farthest(), e.offset.y));
        }}
        style={{ height: 400, backgroundColor: "#f4f4f4" }}
      >
        <View style={{ height: 1000, backgroundColor: "#dde6ff" }} />
        <If when={grown()}>
          <View style={{ height: 1300, backgroundColor: "#f5e6d0" }} />
        </If>
      </Scroll>
    </View>
  );
}

mount(App);
