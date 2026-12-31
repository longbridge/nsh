import { mount, Scroll, signal, Text, View } from "nsh";

const LINES = Array.from({ length: 60 }, (_, i) => i);

function App() {
  const selection = signal("none");
  const offset = signal(0);
  return (
    <View style={{ flex: 1, backgroundColor: "#ffffff", paddingTop: 60, paddingHorizontal: 40 }}>
      <Scroll testID="page" style={{ height: 394, flexGrow: 0 }} onScroll={(e) => offset.set(Math.round(e.offset.y))}>
        <View
          selectable
          // The test's long press goes to views that listen to touches.
          onTouchStart={() => {}}
          onSelectionChange={({ text, dragging }) => selection.set(JSON.stringify({ lines: text.split("\n"), dragging }))}
        >
          <Each of={LINES} key={(line) => line}>
            {(i) => (
              <View style={{ height: 30, flexDirection: "row", alignItems: "flex-start" }}>
                <Text testID={`line${i()}`} style={{ fontSize: 14, lineHeight: 30 }}>{`line${i()}`}</Text>
                {/* Under the end of the line before, where that one's handle hangs. */}
                <View testID={`grip${i() - 1}`} style={{ width: 8, height: 20 }} />
              </View>
            )}
          </Each>
        </View>
      </Scroll>
      <Text>{`Selection: ${selection()}`}</Text>
      <Text>{`Offset: ${offset()}`}</Text>
    </View>
  );
}

mount(App);
