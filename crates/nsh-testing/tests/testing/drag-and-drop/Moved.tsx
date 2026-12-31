import { createAnimatedValue, List, mount, Scroll, signal, Text, View } from "nsh";

// Boxes that clip a larger destination, each drawn away from where it is
// laid out: by an animated value, in a mirrored list, and as the sticky row
// of a list scrolling itself and of one in its parent's viewport.
const rows = Array.from({ length: 40 }, (_, i) => i);
const heard = signal("none");
const x = createAnimatedValue(0);

function Box(props: { name: string; height: number }) {
  return (
    <View style={{ width: 100, height: 40, overflow: "hidden" }}>
      <View onDrop={() => heard.set(props.name)} style={{ width: 380, height: props.height, flexShrink: 0 }} />
    </View>
  );
}

const row = (i: number, name: string) =>
  i === 0 ? <Box name={name} height={600} /> : <View style={{ height: 40 }} />;

mount(() => {
  x.set(100);
  return (
    <View style={{ flex: 1 }}>
      <View testID="source" dragValue="x" style={{ width: 20, height: 20 }} />
      <View style={{ height: 40, transform: [{ translateX: x }] }}>
        <Box name="animated" height={40} />
      </View>
      <List horizontal each={[0]} style={{ direction: "rtl", width: 400, height: 40 }}>
        {() => (
          <View style={{ direction: "ltr", width: 380 }}>
            <Box name="mirrored" height={40} />
          </View>
        )}
      </List>
      <List testID="own" each={rows} stickyHeaderIndices={[0]} estimatedItemSize={40} style={{ height: 100 }}>
        {(i) => row(i(), "own")}
      </List>
      <Scroll testID="parent" style={{ height: 100 }}>
        <List viewport="parent" each={rows} stickyHeaderIndices={[0]} estimatedItemSize={40}>
          {(i) => row(i(), "parent")}
        </List>
      </Scroll>
      <Text>{`Dropped: ${heard()}`}</Text>
    </View>
  );
});
