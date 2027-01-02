import { createAnimatedValue, mount, signal, Text, View } from "nsh";

function App() {
  const x = createAnimatedValue(1);
  const y = createAnimatedValue(2);
  const child = createAnimatedValue(3);
  const drag = createAnimatedValue(0);
  const shift = createAnimatedValue(0);
  const bound = signal(true);
  const log = signal("");
  const status = signal("idle");
  const values = signal("");
  const read = async () => {
    const result = await Promise.all([x, y, child, drag, shift].map((v) => v.getValue()));
    values.set(result.join(" "));
  };
  return (
    <View style={{ flex: 1 }}>
      {/* The parent has no mouse listener. Its child moves from (0, 0) to (36, 12). */}
      <View testID="box" mouse={bound() ? { x, y } : undefined} pan={{ x: drag }} style={{ width: 200, height: 120 }}>
        <View
          testID="child"
          mouse={{ y: child }}
          onMouseEnter={() => log.set("enter")}
          onMouseMove={({ position }) => log.set(`${log()} move ${position.x} ${position.y}`)}
          onMouseLeave={() => log.set("left")}
          style={{ width: 40, height: 30, transform: [{ translateX: 36 }, { translateY: 12 }] }}
        />
      </View>
      <View testID="moving" mouse={{ x: shift }} style={{ width: 160, height: 40, transform: [{ translateX: shift }] }} />
      <View onPress={read}><Text>Read</Text></View>
      <View onPress={() => bound.set(!bound())}><Text>Toggle</Text></View>
      <View onPress={() => x.set(9)}><Text>Set</Text></View>
      <View onPress={() => {
        status.set("running");
        void x.timing(300, { duration: 1000 }).then(({ finished }) => status.set(finished ? "ended" : "interrupted"));
      }}><Text>Start</Text></View>
      <Text>{`Values: ${values()}`}</Text>
      <Text>{`Event: ${log()}`}</Text>
      <Text>{`Animation: ${status()}`}</Text>
    </View>
  );
}

mount(App);
