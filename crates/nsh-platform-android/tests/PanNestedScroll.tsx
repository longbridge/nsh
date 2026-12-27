import { mount, Scroll, type ScrollRef, signal, Text, View } from "nsh";

// Horizontal scroll strips nested inside horizontal `panActivation` views:
// 1. Native pan + touch tracking (`onTouchStart` + `onPanStart`) with a 5pt
//    active offset (below Android's 8dp touch slop, so `TouchTracker` decides
//    before `ScrollBox` crosses slop even on multi-sample drags).
// 2. JS responder (`onResponderGrant` blocking native) with a 5pt active offset.
// 3. Issue #8513 setup (`activeOffsetX: 12, failOffsetY: 12`, both native pan
//    and touch tracking) for slow drags, boundary drags and quick swipes.
function App() {
  const panOffset = signal(0);
  const outerPan = signal("still");
  const respOffset = signal(0);
  const responder = signal("still");
  const quickOffset = signal(0);
  const quickOuter = signal("still");
  let respScroll!: ScrollRef;

  const reset = () => {
    outerPan.set("still");
    responder.set("still");
    quickOuter.set("still");
  };

  return (
    <View style={{ flex: 1, paddingTop: 60, paddingHorizontal: 16, gap: 10 }}>
      <Text>{`pan-scroll: ${panOffset() > 10 ? "scrolled" : "at start"}`}</Text>
      <Text>{`outer-pan: ${outerPan()}`}</Text>
      <Text>{`resp-scroll: ${respOffset() > 500 ? "at end" : respOffset() > 10 ? "scrolled" : "at start"}`}</Text>
      <Text>{`responder: ${responder()}`}</Text>
      <Text>{`quick-scroll: ${quickOffset() > 10 ? "scrolled" : "at start"}`}</Text>
      <Text>{`quick-outer: ${quickOuter()}`}</Text>

      <View style={{ flexDirection: "row", gap: 8 }}>
        <View
          testID="reset"
          onPress={reset}
          style={{ paddingHorizontal: 12, paddingVertical: 6, backgroundColor: "#e5e7eb", borderRadius: 6 }}
        >
          <Text>Reset</Text>
        </View>
        <View
          testID="to-end"
          onPress={() => respScroll.scrollTo({ x: 2000, animated: false })}
          style={{ paddingHorizontal: 12, paddingVertical: 6, backgroundColor: "#e5e7eb", borderRadius: 6 }}
        >
          <Text>To End</Text>
        </View>
      </View>

      <View
        testID="pan-gate"
        panActivation={{ activeOffsetX: 5, failOffsetY: 12 }}
        onTouchStart={() => {}}
        onPanStart={() => outerPan.set("panned")}
        style={{ height: 76, backgroundColor: "#f3f4f6", borderRadius: 8 }}
      >
        <Scroll
          testID="pan-scroll"
          horizontal
          onScroll={(e) => panOffset.set(e.offset.x)}
          style={{ flex: 1 }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 8 }}>
            {Array.from({ length: 12 }, (_, i) => (
              <View
                testID={`pan-chip-${i + 1}`}
                style={{ width: 96, height: 52, justifyContent: "center", alignItems: "center", backgroundColor: "#dbeafe", borderRadius: 6 }}
              >
                <Text>{`Pan ${i + 1}`}</Text>
              </View>
            ))}
          </View>
        </Scroll>
      </View>

      <View
        testID="resp-gate"
        panActivation={{ activeOffsetX: 5, failOffsetY: 12 }}
        onResponderGrant={() => {
          responder.set("granted");
          return true;
        }}
        onResponderMove={() => responder.set("moved")}
        style={{ height: 76, backgroundColor: "#f3f4f6", borderRadius: 8 }}
      >
        <Scroll
          ref={respScroll}
          testID="resp-scroll"
          horizontal
          onScroll={(e) => respOffset.set(e.offset.x)}
          style={{ flex: 1 }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 8 }}>
            {Array.from({ length: 12 }, (_, i) => (
              <View
                testID={`resp-chip-${i + 1}`}
                style={{ width: 96, height: 52, justifyContent: "center", alignItems: "center", backgroundColor: "#dcfce7", borderRadius: 6 }}
              >
                <Text>{`Resp ${i + 1}`}</Text>
              </View>
            ))}
          </View>
        </Scroll>
      </View>

      <View
        testID="quick-gate"
        panActivation={{ activeOffsetX: 12, failOffsetY: 12 }}
        onTouchStart={() => {}}
        onPanStart={() => quickOuter.set("panned")}
        style={{ height: 76, backgroundColor: "#f3f4f6", borderRadius: 8 }}
      >
        <Scroll
          testID="quick-scroll"
          horizontal
          onScroll={(e) => quickOffset.set(e.offset.x)}
          style={{ flex: 1 }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 8 }}>
            {Array.from({ length: 12 }, (_, i) => (
              <View
                testID={`quick-chip-${i + 1}`}
                style={{ width: 96, height: 52, justifyContent: "center", alignItems: "center", backgroundColor: "#fef3c7", borderRadius: 6 }}
              >
                <Text>{`Quick ${i + 1}`}</Text>
              </View>
            ))}
          </View>
        </Scroll>
      </View>
    </View>
  );
}

mount(App);
