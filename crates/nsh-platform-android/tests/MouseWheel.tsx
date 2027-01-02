// A mouse's wheel (a tablet's, a Chromebook's) over views that listen to `onWheel`, in and around scroll views.
import { mount, Scroll, signal, Text, View, type WheelEvent } from "nsh";

const heard = signal("");
const turns = signal(0);
const offset = signal(0);
const across = signal(0);
const fixed = signal("");
const say = (name: string) => (e: WheelEvent) => {
  turns.update((n) => n + 1);
  heard.set(
    `${name} ${Math.sign(e.delta.x)} ${Math.sign(e.delta.y)} ${e.deltaMode} ` +
      `${Math.round(e.position.x)},${Math.round(e.position.y)}`,
  );
};

mount(() => (
  <View style={{ flex: 1, paddingTop: 40, padding: 16, gap: 12 }}>
    <Text>{`heard ${heard()}`}</Text>
    <Text>{`turns ${turns()}`}</Text>
    <Text onPress={() => fixed.set("page")}>{`page ${Math.round(offset())}`}</Text>
    <Text onPress={() => fixed.set("strip")}>{`across ${Math.round(across())}`}</Text>
    <Scroll
      testID="page"
      scrollable={fixed() !== "page"}
      style={{ flex: 1 }}
      onScroll={(e) => offset.set(e.offset.y)}
      contentStyle={{ gap: 12 }}
    >
      <View testID="canvas" onWheel={say("canvas")} style={{ height: 100, width: 200, backgroundColor: "#cbd5e1" }}>
        <View testID="inside" style={{ height: 40, width: 40, backgroundColor: "#94a3b8" }} />
      </View>
      <View
        testID="timeline"
        onWheel={say("timeline")}
        panActivation={{ activeOffsetX: 10 }}
        style={{ height: 80, backgroundColor: "#e2e8f0" }}
      />
      <View testID="plain" style={{ height: 80, backgroundColor: "#f1f5f9" }} />
      <View>
        <View onWheel={say("around")}>
          <Scroll
            testID="strip"
            scrollable={fixed() !== "strip"}
            horizontal
            onScroll={(e) => across.set(e.offset.x)}
            style={{ height: 60 }}
          >
            <View style={{ width: 2000, height: 60, backgroundColor: "#cbd5e1" }} />
          </Scroll>
        </View>
        <View
          testID="cover"
          style={{ position: "absolute", left: 0, top: 0, width: 60, height: 60, backgroundColor: "#94a3b8" }}
        />
        <View
          testID="pass"
          style={{ position: "absolute", right: 0, top: 0, width: 60, height: 60, pointerEvents: "none", backgroundColor: "#e2e8f0" }}
        />
      </View>
      <View style={{ height: 2000 }} />
    </Scroll>
  </View>
));
