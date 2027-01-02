import { mount, signal, Text, View } from "nsh";

const got = signal("nothing");
const moveDelay = signal(-1);
const moveCount = signal(0);
let touchStart = 0;
let firstMoveRecorded = false;

function App() {
  return (
    <View class="flex-1 p-4 gap-4 bg-white">
      <View
        testID="btn"
        onPress={() => {}}
        style={{ width: 160, height: 48, backgroundColor: "#112233" }}
        activeStyle={{ backgroundColor: "#aa2233" }}
      >
        <Text>Hold button</Text>
      </View>

      <View class="flex-row gap-4">
        <View
          testID="source"
          dragValue="x"
          dragPreview={
            <View style={{ width: 96, height: 32, backgroundColor: "#cccccc" }}>
              <Text>preview</Text>
            </View>
          }
          style={{ width: 144, height: 48, backgroundColor: "#445566" }}
        >
          <Text>drag me</Text>
        </View>

        <View
          testID="target"
          onDrop={() => got.set("target")}
          style={{ width: 144, height: 48, backgroundColor: "#224488" }}
        >
          <Text>drop here</Text>
        </View>
      </View>

      <View
        testID="pad"
        onTouchStart={(e) => {
          touchStart = e.timestamp;
          firstMoveRecorded = false;
          moveDelay.set(-1);
          moveCount.set(0);
        }}
        onTouchMove={(e) => {
          moveCount.set(moveCount() + 1);
          if (!firstMoveRecorded) {
            firstMoveRecorded = true;
            moveDelay.set(Math.round(e.timestamp - touchStart));
          }
        }}
        style={{ width: 200, height: 48, backgroundColor: "#334455" }}
      >
        <Text>Touch pad</Text>
      </View>

      <Text testID="drop-status">{`dropped=${got()}`}</Text>
      <Text testID="timing">{`delay=${moveDelay()} moves=${moveCount()}`}</Text>
    </View>
  );
}

mount(App);
