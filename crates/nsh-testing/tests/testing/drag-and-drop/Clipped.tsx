import { List, mount, Scroll, signal, Text, View } from "nsh";

// Destinations laid out past what clips them (#8517): the second child of a
// sideways scroll view, over the sidebar beside it, and the rows of a list,
// over the footer below it.
const rows = Array.from({ length: 20 }, (_, i) => i);
const heard = signal("none");

mount(() => (
  <View style={{ flex: 1 }}>
    <View testID="source" dragValue="file" style={{ marginLeft: 140, width: 80, height: 80 }}>
      <Text>Drag me</Text>
    </View>
    <View style={{ flexDirection: "row", height: 80 }}>
      <Scroll testID="scroll" horizontal style={{ width: 120, flexShrink: 0 }}>
        <View style={{ width: 120, height: 80, flexShrink: 0 }} />
        <View
          testID="hidden"
          onDragEnter={() => heard.set("entered")}
          onDrop={() => heard.set("dropped")}
          style={{ width: 120, height: 80, flexShrink: 0 }}
        />
      </Scroll>
      <View testID="sidebar" style={{ width: 120, height: 80 }} />
    </View>
    <List testID="list" each={rows} estimatedItemSize={40} style={{ height: 100 }}>
      {(row) => (
        <View testID={`row-${row()}`} onDrop={() => heard.set(`row ${row()}`)} style={{ height: 40 }}>
          <Text>{`Row ${row()}`}</Text>
        </View>
      )}
    </List>
    <View testID="footer" style={{ height: 20 }} />
    <Text>{`Heard: ${heard()}`}</Text>
  </View>
));
