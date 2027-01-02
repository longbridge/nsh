// Scroll views and lists with a `contentInset` on the web: a horizontal card
// with room on both sides (plain, zoomable, and snapping), a vertical list
// between two bars whose sticky header tracks a static or snapping offset, and
// a vertical scroll view revealing targets clear of its insets.
import {
  createAnimatedValue,
  List,
  type ListRef,
  mount,
  Scroll,
  type ScrollRef,
  signal,
  Text,
  View,
  type ViewRef,
} from "nsh";

const rows = Array.from({ length: 20 }, (_, i) => i);
const items = Array.from({ length: 10 }, (_, i) => i);

const Button = (props: { id: string; onPress: () => void }) => (
  <View testID={props.id} onPress={props.onPress} style={{ padding: 6, backgroundColor: "#ddd" }}>
    <Text>{props.id}</Text>
  </View>
);

function App() {
  let card!: ScrollRef;
  let cover!: ViewRef;
  let list!: ListRef;
  let boxTop!: ViewRef;
  let boxMid!: ViewRef;
  const cardAt = signal(0);
  const measured = signal(999);
  const listAt = signal(0);
  const boxAt = signal(0);
  const zooms = signal(false);
  const snaps = signal(false);
  const bar = signal(40);
  const titled = signal(false);
  const scroll = createAnimatedValue(0);
  const titleEnd = scroll.diffClamp(0, 120, { snap: true }).mul(-1).add(120);

  const measureCover = () => {
    Promise.all([card.measure(), cover.measure()]).then(([outer, inner]) => {
      if (outer && inner) measured.set(Math.round(inner.pagePosition.x - outer.pagePosition.x));
    });
  };

  return (
    <View style={{ padding: 16, gap: 8 }}>
      <View style={{ flexDirection: "row", gap: 12 }}>
        <Text>{`card=${cardAt()}`}</Text>
        <Text>{`measured=${measured()}`}</Text>
        <Text>{`list=${listAt()}`}</Text>
        <Text>{`box=${boxAt()}`}</Text>
      </View>
      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
        {[-48, 0, 56].map((x) => <Button id={`to ${x}`} onPress={() => card.scrollTo({ x, animated: false })} />)}
        <Button id="zooms" onPress={() => zooms.set(true)} />
        <Button id="snaps" onPress={() => snaps.set(true)} />
        <Button id="measure" onPress={measureCover} />
        <Button id="fifth" onPress={() => list.scrollToIndex({ index: 5, animated: false })} />
        <Button id="end" onPress={() => list.scrollToEnd({ animated: false })} />
        <Button id="bar" onPress={() => bar.set(96)} />
        <Button id="titled" onPress={() => titled.set(true)} />
        <Button id="reveal-down" onPress={() => boxMid.reveal({ vertical: "nearest", animated: false })} />
        <Button id="reveal-up" onPress={() => boxTop.reveal({ vertical: "nearest", animated: false })} />
      </View>
      <Scroll
        ref={card}
        testID="card"
        horizontal
        maximumZoomScale={zooms() ? 2 : 1}
        contentInset={{ left: 104, right: 64 }}
        snapToOffsets={snaps() ? [0] : undefined}
        onScroll={(e) => cardAt.set(Math.round(e.offset.x))}
        style={{ width: 304, height: 80, backgroundColor: "#ccc" }}
      >
        <View ref={cover} testID="cover" style={{ width: 304, height: 80, backgroundColor: "#fc0" }} />
      </Scroll>
      <View style={{ flexDirection: "row", gap: 16 }}>
        <List
          ref={list}
          testID="list"
          each={rows}
          stickyHeaderIndices={[0]}
          stickyHeaderOffset={titled() ? titleEnd : bar()}
          contentInset={{ top: bar(), bottom: 32 }}
          onScroll={(e) => listAt.set(Math.round(e.offset.y))}
          scrollValue={scroll}
          style={{ width: 304, height: 304, backgroundColor: "#ccc" }}
        >
          {(row) => (
            <View testID={`row ${row()}`} style={{ height: 48, backgroundColor: "#fff" }}>
              <Text>{`Row ${row()}`}</Text>
            </View>
          )}
        </List>
        <Scroll
          testID="box"
          contentInset={{ top: 40, bottom: 48 }}
          onScroll={(e) => boxAt.set(Math.round(e.offset.y))}
          style={{ width: 304, height: 240, backgroundColor: "#ccc" }}
        >
          {items.map((i) => (
            <View
              ref={i === 0 ? (el) => { boxTop = el; } : i === 5 ? (el) => { boxMid = el; } : undefined}
              testID={i === 0 ? "box-top" : i === 5 ? "box-mid" : `box-${i}`}
              style={{ height: 48, backgroundColor: "#fff" }}
            >
              <Text>{`Item ${i}`}</Text>
            </View>
          ))}
        </Scroll>
      </View>
    </View>
  );
}

mount(() => <App />);
