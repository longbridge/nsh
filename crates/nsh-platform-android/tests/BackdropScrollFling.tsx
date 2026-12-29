import { mount, Scroll, type ScrollRef, signal, Text, View } from "nsh";

// Run via backdrop-scroll-fling.test.tsx (--target android, API 31+):
// A vertical scroll view covered by stacked blurred overlays reports each fling's
// travel, event count, max single-step jump, and max events arriving in a single
// 4 ms burst (multiple computeScroll calls in one VSync frame).
function App() {
  const blur = signal(true);
  const zoom = signal(false);
  const scale = signal("1.0");
  const report = signal("ready");

  let scroller: ScrollRef | undefined;
  let seq = 0;
  let dragEndTime = 0;
  let dragEndY = 0;
  let lastY = 0;
  let maxStep = 0;
  let times: number[] = [];

  const rows = Array.from({ length: 30 }, (_, i) => i);

  return (
    <View class="flex-1 flex-col bg-white">
      <View class="flex-row items-center gap-2 px-3 pb-2" style={{ paddingTop: 48 }}>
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
        <Text testID="report">{report()}</Text>
      </View>
      <View class="relative flex-1 min-h-0">
        <Scroll
          ref={(node) => (scroller = node)}
          testID="page"
          class="flex-1"
          minimumZoomScale={1}
          maximumZoomScale={zoom() ? 3 : 1}
          onScroll={(e) => {
            const s = e.zoomScale.toFixed(1);
            if (s !== scale()) scale.set(s);
            const y = e.offset.y;
            if (dragEndTime > 0) {
              const step = Math.abs(y - lastY);
              if (step > maxStep) maxStep = step;
              times.push(Date.now());
            }
            lastY = y;
          }}
          onScrollDragEnd={(e) => {
            dragEndTime = Date.now();
            dragEndY = e.offset.y;
            lastY = e.offset.y;
            maxStep = 0;
            times = [];
            report.set("flinging");
          }}
          onMomentumEnd={(e) => {
            if (dragEndTime <= 0) return;
            const duration = Date.now() - dragEndTime;
            const distance = Math.round(Math.abs(e.offset.y - dragEndY));
            let maxBurst = 0;
            for (let i = 0, j = 0; i < times.length; i++) {
              while (times[i]! - times[j]! > 4) j++;
              const count = i - j + 1;
              if (count > maxBurst) maxBurst = count;
            }
            report.set(
              `dist:${distance} dur:${duration} events:${times.length} burst:${maxBurst} maxStep:${Math.round(maxStep)} seq:${++seq}`,
            );
            dragEndTime = 0;
          }}
        >
          <View class="gap-3 px-3 pb-6" style={{ paddingTop: 96 }}>
            <Each of={rows} key={(i) => i}>
              {(i) => (
                <View class="gap-1">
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
            style={{ height: 80, backdropFilter: "blur(7px)", pointerEvents: "none" }}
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
