import { mount, PanResponder, signal, Text, View, type ViewRef } from "nsh";

const log = signal<string[]>([]);
const add = (line: string): void => log.set([...log(), line]);
let node: ViewRef | undefined;

const pan = PanResponder.create({
  onMoveShouldSetPanResponder: (_e, g) => Math.abs(g.dx) > 5,
  onPanResponderGrant: () => {
    add("grant");
    void node?.measure().then((m) => add(`measured ${m === null ? "null" : m.pagePosition.x}`));
  },
  onPanResponderMove: (_e, g) => add(`move ${g.dx}`),
  onPanResponderRelease: (_e, g) => add(`release ${g.dx} ${g.stateID > 0}`),
});

mount(() => (
  <View onTouchStart={(e) => add(`outer start ${e.pageX} ${e.touches.length}`)} onTouchStartCapture={() => add("outer capture")}>
    <View ref={(n: ViewRef) => (node = n)} {...pan.panHandlers} />
    <Text>{log().join("\n")}</Text>
  </View>
));
