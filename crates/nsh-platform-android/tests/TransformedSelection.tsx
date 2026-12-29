import { mount, signal, Text, View } from "nsh";

// The same words three times: as they are, in an area drawn at half its size, and at half their size in an area that is
// not. A selection starts at the same place of each. The fourth is scaled in its area only once words of it are selected.
const selected = signal("none");
const shrunk = signal(false);
const words = "one two three four five";
const places = [25, 82, 150, 220];
const top = { full: 0, half: 100, inner: 200, later: 260 };
type Id = keyof typeof top;

function Area(p: { id: Id }) {
  const half = [{ scale: 0.5 }];
  return (
    <View
      selectable
      testID={p.id}
      // The test's long press goes to views that listen to touches.
      onTouchStart={() => {}}
      onSelectionChange={({ text, bounds }) => {
        selected.set(JSON.stringify({ text, bounds }));
        if (p.id === "later" && text) setTimeout(() => shrunk.set(true), 300);
      }}
      style={{
        position: "absolute",
        top: top[p.id],
        width: 600,
        height: 60,
        transformOrigin: "0% 0%",
        transform: p.id === "half" ? half : undefined,
      }}
    >
      <View style={{ width: 600, height: 60, transformOrigin: "0% 0%", transform: p.id === "inner" || (p.id === "later" && shrunk()) ? half : undefined }}>
        <Text style={{ fontSize: 30, lineHeight: 60 }}>{words}</Text>
      </View>
    </View>
  );
}

mount(() => (
  <View style={{ flex: 1, paddingTop: 60 }}>
    <View style={{ height: 360 }}>
      <Area id="full" />
      <Area id="half" />
      <Area id="inner" />
      <Area id="later" />
      {(Object.keys(top) as Id[]).map((id) =>
        places.map((x, i) => {
          const scale = id === "full" || id === "later" ? 1 : 0.5;
          return (
            <View
              testID={`${id}-${i}`}
              onTouchStart={() => {}}
              style={{
                pointerEvents: "none",
                position: "absolute",
                left: x * scale - 2,
                top: top[id] + 30 * scale - 2,
                width: 4,
                height: 4,
              }}
            />
          );
        }),
      )}
    </View>
    <Text>{`Selection: ${selected()}`}</Text>
  </View>
));
