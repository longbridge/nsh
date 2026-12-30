import { mount, signal, View } from "nsh";

// Outlines that grow, and one that changes its color, in a transition: on a plain view, and on views that clip a child
// larger than they are. Small views beside the boxes mark where the test reads a color.
const DURATION = 3000;
const boxes = { plain: {}, clip: { overflow: "hidden" }, round: { overflow: "hidden", borderRadius: 16 } } as const;

function App() {
  const on = signal(false);
  const moving = { transitionProperty: "all", transitionDuration: DURATION, transitionTimingFunction: "linear" } as const;
  return (
    <View testID="root" style={{ position: "absolute", left: 0, top: 0, right: 0, bottom: 0, backgroundColor: "#ffffff" }}>
      {(Object.keys(boxes) as (keyof typeof boxes)[]).map((id, i) => (
        <>
          <View
            testID={id}
            style={{
              position: "absolute", left: 60, top: 80 + i * 110, width: 100, height: 60, backgroundColor: "#dddddd",
              outlineColor: "#ff0000", outlineWidth: on() ? 20 : 0, ...boxes[id], ...moving,
            }}
          >
            <View style={{ position: "absolute", left: 20, top: 10, width: id === "plain" ? 40 : 200, height: 20, backgroundColor: "#00ff00" }} />
          </View>
          <View testID={`${id}-near`} style={{ position: "absolute", left: 162, top: 115 + i * 110, width: 2, height: 2 }} />
          <View testID={`${id}-far`} style={{ position: "absolute", left: 176, top: 115 + i * 110, width: 2, height: 2 }} />
          <View testID={`${id}-out`} style={{ position: "absolute", left: 200, top: 99 + i * 110, width: 2, height: 2 }} />
        </>
      ))}
      <View
        testID="color"
        style={{
          position: "absolute", left: 60, top: 420, width: 100, height: 60, backgroundColor: "#dddddd",
          outlineColor: on() ? "#0000ff" : "#ff0000", outlineWidth: 12, ...moving,
        }}
      />
      <View testID="color-ring" style={{ position: "absolute", left: 165, top: 449, width: 2, height: 2 }} />
      <View testID="go" onPress={() => on.set(!on())} style={{ position: "absolute", left: 60, top: 520, width: 100, height: 44, backgroundColor: "#cccccc" }} />
    </View>
  );
}

mount(App);
