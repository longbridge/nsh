import { mount, signal, Text, View } from "nsh";

function App() {
  const presses = signal(0);
  const longs = signal(0);
  const responderMoves = signal(0);
  const startResponderMoves = signal(0);
  const showRemovable = signal(true);

  return (
    <View class="flex-1 p-4 gap-3 bg-white">
      <View
        testID="plain"
        style={{ height: 32, backgroundColor: "#112233" }}
        activeStyle={{ backgroundColor: "#aa2233" }}
      />

      <View
        testID="parent"
        style={{ padding: 6, backgroundColor: "#223344" }}
        activeStyle={{ backgroundColor: "#bb3344" }}
      >
        <View
          testID="button"
          onPress={() => presses.set(presses() + 1)}
          style={{ height: 32, backgroundColor: "#112233" }}
          activeStyle={{ backgroundColor: "#aa2233" }}
        >
          <Text>Press me</Text>
        </View>
      </View>

      <View
        testID="hover-press"
        onPress={() => {}}
        style={{ height: 32, backgroundColor: "#112233" }}
        hoverStyle={{ backgroundColor: "#334455" }}
        activeStyle={{ backgroundColor: "#aa2233" }}
      />

      <View
        testID="move-responder"
        onMoveShouldSetResponder={() => true}
        onResponderGrant={() => true}
        onResponderMove={() => responderMoves.set(responderMoves() + 1)}
      >
        <View
          testID="move-child"
          onPress={() => presses.set(presses() + 1)}
          style={{ height: 32, backgroundColor: "#112233" }}
          activeStyle={{ backgroundColor: "#aa2233" }}
        />
      </View>

      <View
        testID="start-responder"
        onStartShouldSetResponder={() => true}
        onResponderGrant={() => true}
        onResponderMove={() => startResponderMoves.set(startResponderMoves() + 1)}
      >
        <View
          testID="start-child"
          style={{ height: 32, backgroundColor: "#112233" }}
          activeStyle={{ backgroundColor: "#aa2233" }}
        />
      </View>

      <Text>
        {"Before "}
        <Text
          testID="span-link"
          onPress={() => presses.set(presses() + 1)}
          style={{ color: "#112233" }}
          activeStyle={{ color: "#aa2233" }}
        >
          Tap span
        </Text>
      </Text>

      <View
        testID="toggle-remove"
        onPress={() => showRemovable.set(!showRemovable())}
        style={{ height: 24, backgroundColor: "#445566" }}
      >
        <Text>Toggle removable</Text>
      </View>
      <If when={showRemovable()}>
        <View
          testID="removable"
          delayLongPress={80}
          onPress={() => presses.set(presses() + 1)}
          onLongPress={() => longs.set(longs() + 1)}
          style={{ height: 24, backgroundColor: "#112233" }}
          activeStyle={{ backgroundColor: "#aa2233" }}
        />
      </If>

      <Text>{`presses=${presses()} longs=${longs()} responder=${responderMoves()} startResponder=${startResponderMoves()}`}</Text>
    </View>
  );
}

mount(App);
