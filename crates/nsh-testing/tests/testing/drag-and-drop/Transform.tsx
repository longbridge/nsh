import { mount, platform, signal, Text, View } from "nsh";

// Native hosts can report fractional points even for integer coordinates.
const pair = (a: number, b: number) => `${Math.round(a)},${Math.round(b)}`;

mount(() => {
  const start = signal("");
  const down = signal("");
  const pressed = signal(false);
  const dropped = signal("");
  const selected = signal("");
  const shift = signal(0);
  const end = signal("");
  const present = signal(true);
  const path = signal("");
  return (
    <View style={{ flex: 1 }}>
      <View style={{ transform: [{ translateX: 80 }] }}>
        <View
          testID="source"
          dragValue="card"
          onTouchStart={(e) => start.set(`${pair(e.locationX, e.locationY)} at ${pair(e.pageX, e.pageY)}`)}
          onPressDown={(e) => down.set(`${pair(e.position.x, e.position.y)} at ${pair(e.pagePosition.x, e.pagePosition.y)}`)}
          onPress={() => pressed.set(true)}
          style={{ width: 40, height: 40 }}
        />
      </View>
      <View
        testID="target"
        onDrop={({ x, y }) => dropped.set(pair(x, y))}
        style={{ marginLeft: 140, width: 40, height: 40, transform: [{ translateX: 100 }] }}
      />
      <Text>{`Start: ${start()}`}</Text>
      <Text>{`Down: ${down()}`}</Text>
      <Text>{`Pressed: ${pressed()}`}</Text>
      <Text>{`Dropped: ${dropped()}`}</Text>
      <View
        selectable
        onSelectionChange={({ text }) => selected.set(text)}
        style={{ alignItems: "flex-start", transform: [{ translateX: 100 }] }}
      >
        <Text testID="first">0123456789</Text>
        <Text>9876543210</Text>
      </View>
      <Text>{`Selected: ${selected()}`}</Text>
      <View
        testID="moving"
        onTouchStart={() => shift.set(40)}
        onTouchEnd={(e) => end.set(`${Math.round(e.locationX)} at ${Math.round(e.pageX)}`)}
        style={{ width: 40, height: 40, transform: [{ translateX: shift() }] }}
      />
      <Text>{`End: ${end()}`}</Text>
      <View
        testID={`parent-${platform.os}`}
        style={{ height: 40 }}
        onTouchCancel={(e) => path.set(`${path()} cancel ${pair(e.locationX, e.pageX)}`)}
        onTouchMove={(e) => path.set(`${path()} ${pair(e.locationX, e.pageX)}`)}
        onTouchEnd={(e) => path.set(`${path()} end ${pair(e.locationX, e.pageX)}`)}
      >
        <If when={present()}>
          <View testID="removable" onTouchStart={() => present.set(false)} style={{ width: 40, height: 40 }} />
        </If>
      </View>
      <Text>{`Path:${path()}`}</Text>
    </View>
  );
});
