// Scroll views with a `contentInset`: a card with room on both sides, and a list between two bars, whose header sticks
// below the first one or below a title that hides as the list scrolls. Lengths are multiples of 8, whole pixels at a
// phone's density (2.625, 2.75).
import { createAnimatedValue, List, type ListRef, mount, Scroll, type ScrollRef, signal, Text, View } from "nsh";

const rows = Array.from({ length: 20 }, (_, i) => i);

const Button = (props: { id: string; onPress: () => void }) => (
  <View testID={props.id} onPress={props.onPress} style={{ padding: 8, backgroundColor: "#ddd" }}>
    <Text>{props.id}</Text>
  </View>
);

function App() {
  let card!: ScrollRef;
  let list!: ListRef;
  const cardAt = signal(0);
  const listAt = signal(0);
  const zooms = signal(false);
  const bar = signal(40);
  const growsInDrag = signal(false);
  const titled = signal(false);
  const scroll = createAnimatedValue(0);
  const titleEnd = scroll.diffClamp(0, 120, { snap: true }).mul(-1).add(120);
  return (
    <View style={{ padding: 40, gap: 8 }}>
      <Text>{`card=${cardAt()}`}</Text>
      <Text>{`list=${listAt()}`}</Text>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
        {[-48, 0, 56].map((x) => <Button id={`to ${x}`} onPress={() => card.scrollTo({ x, animated: false })} />)}
        <Button id="zooms" onPress={() => zooms.set(true)} />
        <Button id="fifth" onPress={() => list.scrollToIndex({ index: 5, animated: false })} />
        <Button id="end" onPress={() => list.scrollToEnd({ animated: false })} />
        <Button id="bar" onPress={() => bar.set(96)} />
        <Button id="bar in a drag" onPress={() => growsInDrag.set(true)} />
        <Button id="titled" onPress={() => titled.set(true)} />
      </View>
      <Scroll
        ref={card}
        testID="card"
        horizontal
        maximumZoomScale={zooms() ? 2 : 1}
        contentInset={{ left: 104, right: 64 }}
        snapToOffsets={[0]}
        onScroll={(e) => cardAt.set(Math.round(e.offset.x))}
        style={{ width: 304, height: 80, backgroundColor: "#ccc" }}
      >
        <View testID="cover" style={{ width: 304, height: 80, backgroundColor: "#fc0" }} />
      </Scroll>
      <List
        ref={list}
        testID="list"
        each={rows}
        stickyHeaderIndices={[0]}
        stickyHeaderOffset={titled() ? titleEnd : bar()}
        contentInset={{ top: bar(), bottom: 32 }}
        onScroll={(e) => {
          listAt.set(Math.round(e.offset.y));
          if (growsInDrag() && e.offset.y > 120) setTimeout(() => bar.set(96), 1000);
        }}
        scrollValue={scroll}
        style={{ height: 304, backgroundColor: "#ccc" }}
      >
        {(row) => (
          <View testID={`row ${row()}`} style={{ height: 48, backgroundColor: "#fff" }}>
            <Text>{`Row ${row()}`}</Text>
          </View>
        )}
      </List>
    </View>
  );
}

mount(() => <App />);
