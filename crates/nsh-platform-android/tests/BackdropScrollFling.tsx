import { mount, Scroll, type ScrollRef, signal, Text, View } from "nsh";

// Run via backdrop-scroll-fling.test.tsx (--target android, API 31+):
// Compare the same gesture with and without the blurred bars. Measure until
// the last movement, excluding Android's delay before onMomentumEnd.
function App() {
  const blur = signal(true);
  const tint = signal(false);
  const zoom = signal(false);
  const horizontal = signal(false);
  const snap = signal(false);
  const scale = signal("1.0");
  const report = signal("ready");

  let scroller: ScrollRef | undefined;
  let seq = 0;
  let dragEndTime = 0;
  let start = 0;
  let last = 0;
  let duration = 0;
  let events = 0;
  let maxStep = 0;
  const position = (offset: { x: number; y: number }) => (horizontal() ? offset.x : offset.y);

  const rows = Array.from({ length: 30 }, (_, i) => i);

  return (
    <View class="flex-1 flex-col bg-white">
      <View class="flex-row flex-wrap items-center gap-2 px-3 pb-2" style={{ paddingTop: 48 }}>
        <View
          testID="toggle"
          onPress={() => {
            blur.set(!blur());
            dragEndTime = 0;
            report.set("ready");
          }}
        >
          <Text testID="mode">{blur() ? "blur:on" : "blur:off"}</Text>
        </View>
        <View
          testID="zoom"
          onPress={() => {
            zoom.set(!zoom());
            scale.set("1.0");
            dragEndTime = 0;
            report.set("ready");
          }}
        >
          <Text testID="zoom-mode">{zoom() ? "zoom:on" : "zoom:off"}</Text>
        </View>
        <View
          testID="zoom2"
          onPress={() => {
            scroller?.zoomTo({ scale: 2, x: 0, y: 0, animated: false });
            dragEndTime = 0;
            report.set("ready");
          }}
        >
          <Text testID="scale">{`scale:${scale()}`}</Text>
        </View>
        <View testID="axis" onPress={() => horizontal.set(!horizontal())}>
          <Text>{horizontal() ? "axis:x" : "axis:y"}</Text>
        </View>
        <View testID="snap" onPress={() => snap.set(!snap())}>
          <Text>{snap() ? "snap:on" : "snap:off"}</Text>
        </View>
        <View testID="tint" onPress={() => tint.set(!tint())}>
          <Text>{tint() ? "tint:on" : "tint:off"}</Text>
        </View>
      </View>
      <Text testID="report" class="px-3 text-xs" style={{ height: 40 }}>
        {report()}
      </Text>
      <View class="relative flex-1 min-h-0">
        <Scroll
          ref={(node) => (scroller = node)}
          testID="page"
          class="flex-1"
          horizontal={horizontal()}
          snapToInterval={snap() ? 200 : 0}
          minimumZoomScale={1}
          maximumZoomScale={zoom() ? 3 : 1}
          onScroll={(e) => {
            const s = e.zoomScale.toFixed(1);
            if (s !== scale()) scale.set(s);
            const at = position(e.offset);
            if (!dragEndTime || at === last) return;
            maxStep = Math.max(maxStep, Math.abs(at - last));
            events++;
            duration = Date.now() - dragEndTime;
            last = at;
          }}
          onScrollDragEnd={(e) => {
            dragEndTime = Date.now();
            start = last = position(e.offset);
            maxStep = 0;
            events = 0;
            duration = 0;
            report.set("flinging");
          }}
          onMomentumEnd={(e) => {
            if (dragEndTime <= 0) return;
            const end = position(e.offset);
            const distance = Math.round(Math.abs(end - start));
            maxStep = Math.max(maxStep, Math.abs(end - last));
            report.set(
              `dist:${distance} dur:${duration} events:${events} maxStep:${Math.round(maxStep)} end:${Math.round(end)} seq:${++seq}`,
            );
            dragEndTime = 0;
          }}
        >
          <View class="gap-3 px-3 pb-6" style={{ paddingTop: 96, flexDirection: horizontal() ? "row" : "column" }}>
            <Each of={rows} key={(i) => i}>
              {(i) => (
                <View class="gap-1 shrink-0">
                  <Text class="text-xs">{`Section ${i()}`}</Text>
                  <View
                    class="gap-1 px-4 py-3"
                    style={{
                      borderRadius: 12,
                      backgroundColor: i() % 2 === 0 ? "#e8eef4" : "#f6f7f9",
                    }}
                  >
                    <Text class="text-base">{`Card title ${i()}`}</Text>
                    <Text class="text-sm">{`Subtitle text for row ${i()}`}</Text>
                  </View>
                </View>
              )}
            </Each>
          </View>
        </Scroll>
        <If when={blur()}>
          <View
            testID="bar-low"
            class="absolute inset-x-0 top-0"
            style={{
              height: 80,
              backgroundColor: tint() ? "#ffffff22" : "transparent",
              backdropFilter: "blur(7px)",
              pointerEvents: "none",
            }}
          />
          <View
            testID="bar-high"
            class="absolute inset-x-0 top-0"
            style={{ height: 80, backdropFilter: "blur(20px)", pointerEvents: "none" }}
          />
          <View
            testID="bar-bottom"
            class="absolute inset-x-0 bottom-0"
            style={{ height: 64, backdropFilter: "blur(16px)", pointerEvents: "none" }}
          />
        </If>
      </View>
    </View>
  );
}

mount(App);
