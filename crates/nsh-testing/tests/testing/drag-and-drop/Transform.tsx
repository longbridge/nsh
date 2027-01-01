import { mount, signal, Text, View } from "nsh";

mount(() => {
  const start = signal("");
  const down = signal("");
  const pressed = signal(false);
  const dropped = signal("");
  const selected = signal("");
  const shift = signal(0);
  const end = signal("");
  return (
    <View style={{ flex: 1 }}>
      <View style={{ transform: [{ translateX: 80 }] }}>
        <View
          testID="source"
          dragValue="card"
          onTouchStart={(e) => start.set(`${e.locationX},${e.locationY} at ${e.pageX},${e.pageY}`)}
          onPressDown={(e) => down.set(`${e.position.x},${e.position.y} at ${e.pagePosition.x},${e.pagePosition.y}`)}
          onPress={() => pressed.set(true)}
          style={{ width: 40, height: 40 }}
        />
      </View>
      <View
        testID="target"
        onDrop={({ x, y }) => dropped.set(`${x},${y}`)}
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
        onTouchEnd={(e) => end.set(`${e.locationX} at ${e.pageX}`)}
        style={{ width: 40, height: 40, transform: [{ translateX: shift() }] }}
      />
      <Text>{`End: ${end()}`}</Text>
    </View>
  );
});
