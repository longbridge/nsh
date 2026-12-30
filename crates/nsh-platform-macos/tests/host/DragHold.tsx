import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";

const got = signal("nothing");
const longs = signal(0);

// A panel that a drag swipes away: the drag closes its own window.
function Panel() {
  return (
    <View
      testID="panel"
      class="flex-1 bg-white"
      pan={{ x: true, y: true }}
      onPanStart={() => Window.get("panel")?.close()}
    >
      <Text>panel body</Text>
    </View>
  );
}

function App() {
  return (
    <View class="flex-1 p-4 gap-4 bg-white">
      <View
        testID="btn"
        onPress={() => {}}
        delayLongPress={150}
        onLongPress={() => longs.set(longs() + 1)}
        style={{ width: 140, height: 40, backgroundColor: "#112233" }}
        activeStyle={{ backgroundColor: "#aa2233" }}
      >
        <Text>Hold button</Text>
      </View>

      <View
        testID="source"
        dragValue="x"
        dragPreview={
          <View class="w-24 h-7 bg-gray-300">
            <Text>preview</Text>
          </View>
        }
        style={{ width: 120, height: 36, backgroundColor: "#445566" }}
      >
        <Text>drag me</Text>
      </View>

      <View
        onDrop={() => got.set("target")}
        style={{ width: 140, height: 60, backgroundColor: "#224488" }}
      >
        <View testID="target" class="flex-1" />
      </View>

      <View
        testID="open"
        onPress={() => Window.open(Panel, { id: "panel", title: "Panel", defaultSize: { width: 240, height: 200 } })}
      >
        <Text>Open panel</Text>
      </View>

      <Text>{`dropped=${got()} longs=${longs()}`}</Text>
    </View>
  );
}

mount(App);
