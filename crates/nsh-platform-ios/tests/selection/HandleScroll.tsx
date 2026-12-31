import { mount, Scroll, signal, Text, View } from "nsh";

const LINES = Array.from({ length: 60 }, (_, i) => `line${i}`);

function App() {
  const selection = signal("none");
  const offset = signal(0);
  return (
    <View style={{ flex: 1, padding: 16, gap: 8 }}>
      <Scroll testID="page" style={{ height: 394, flexGrow: 0 }} onScroll={(e) => offset.set(Math.round(e.offset.y))}>
        <View
          selectable
          onTouchStart={() => {}}
          style={{ alignItems: "flex-start" }}
          onSelectionChange={({ text, dragging }) => selection.set(JSON.stringify({ lines: text.split("\n"), dragging }))}
        >
          <Each of={LINES} key={(line) => line}>{(line) => <Text testID={line()} style={{ height: 30 }}>{line()}</Text>}</Each>
        </View>
      </Scroll>
      <Text>{`Selection: ${selection()}`}</Text>
      <Text>{`Offset: ${offset()}`}</Text>
    </View>
  );
}

mount(App);
