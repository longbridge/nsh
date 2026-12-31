import { Animated, Canvas, createAnimatedValue, createMotion, effect, LayoutAnimation, mount, nativeComponent, reduceMotion, signal, Text, untracked, View } from "nsh";

const log = signal<string[]>([]);
// (Untracked: an effect notes too.)
const note = (line: string): void => log.set([...untracked(log), line]);

// A value's own operations, and `stop`'s read of where it stopped.
const v = createAnimatedValue(5);
v.set(2);
v.setOffset(1);
v.flattenOffset();
v.extractOffset();
v.stop().then((r: { value: number }): void => note(`stopped ${r.value}`));

// A composite started, stopped and reset.
const loop = Animated.loop(Animated.timing(v, { toValue: 10, duration: 100 }));
loop.start();
loop.stop();
loop.reset();

// A motion played, stopped and put back at rest.
const m = createMotion({ initial: { opacity: 0.5 } });
m.play("shake").then((r: { finished: boolean }): void => note(`shake ${r.finished}`));
m.stop();
m.reset();

LayoutAnimation.configureNext(LayoutAnimation.create(1500, "linear", "scaleXY"), (): void => note("layout done"));
LayoutAnimation.spring();

effect(() => {
  note(`reduce ${reduceMotion()}`);
});

// A native component's prop bound to the value, then given a number.
const Gauge = nativeComponent<{ progress: number }>("test/gauge", { props: ["progress"] });
const plain = signal(false);

const tint = v.interpolate({ inputRange: [0, 1], outputRange: ["#000000", "#ffffff"] });

mount(() => (
  <View>
    <Canvas
      style={{ width: 10, height: 10 }}
      draw={(cx) => {
        cx.fillStyle = tint;
        cx.fillRect(v, 0, 5, 5);
      }}
    />
    <Gauge progress={plain() ? 0.5 : v} />
    <View onPress={() => plain.set(true)} />
    <Text>{log().join("\n")}</Text>
  </View>
));
