import { Animated, createAnimatedValue, createMotion, Easing, LayoutAnimation, motions, reduceMotion, signal, Text, View, mount } from "nsh";
import type { AnimatedValue } from "nsh";

const log = signal<string[]>([]);
const note = (line: string): void => log.set([...log(), line]);

// Easing: curves in their "in" form, turned around.
const out = Easing.out(Easing.cubic);
note(`easing ${JSON.stringify(out)} ${JSON.stringify(Easing.out(Easing.bezier(0.1, 0.2, 0.3, 0.4)))} ${JSON.stringify(Easing.back())} ${JSON.stringify(Easing.steps(4))}`);
const sampled = Easing.sample(Easing.linear, 3);
note(`sample ${sampled.join(",")}`);
note(`springs ${Animated.sampleSpring({ toValue: 1 }).length > 10} ${Animated.sampleDecay({ velocity: 100 }).length > 1}`);
note(`motions ${motions.fadeIn.kind} ${Object.keys(motions).length > 10}`);
note(`reduce ${reduceMotion()}`);
note(`layout ${LayoutAnimation.Types.spring} ${LayoutAnimation.Presets.spring.duration > 0}`);

const fade = createAnimatedValue(0);
const slide: AnimatedValue = createAnimatedValue(1);
const y = slide.interpolate({ inputRange: [0, 1], outputRange: [14, 0] });
// The same operation again is the same node.
const again = slide.interpolate({ inputRange: [0, 1], outputRange: [14, 0] });
note(`same ${y.__av === again.__av}`);
const tint = fade.interpolate({ inputRange: [0, 1], outputRange: ["#ff0000", "#0000ff"] });

fade.timing(1, { duration: 200, easing: out }).then((r: { finished: boolean }): void => note(`timing ${r.finished}`));
slide.spring(0, { stiffness: 300, damping: 30 }).then((r: { finished: boolean }): void => note(`spring ${r.finished}`));
fade.getValue().then((v: number): void => note(`value ${v}`));

const seq = Animated.sequence([
  Animated.timing(fade, { toValue: 0.5, duration: 100 }),
  Animated.delay(50),
  Animated.loop(Animated.spring(slide, { toValue: 1 }), { iterations: 2 }),
]);
seq.start((r: { finished: boolean }): void => note(`callback ${r.finished}`)).then((r: { finished: boolean }): void => note(`sequence ${r.finished}`));
const staggered = Animated.stagger(70, [Animated.timing(fade, { toValue: 1 }), Animated.keyframes(slide, { keyframes: [0, 1], duration: 100 })], { from: "center" });
fade.keyframes([0, 1, 0.5], { duration: 300, easing: Easing.steps(3), iterations: "infinite", direction: "alternate" });

const m = createMotion({ enter: "fadeInUp", delay: 40 });
const parallel = Animated.parallel([staggered, m.animation("pulse", { duration: 600 })]);
parallel.start();

mount(() => (
  <View>
    <View style={{ opacity: fade, transform: [{ translateY: y }, { rotate: "45deg" }], backgroundColor: tint }} />
    <View style={{ scale: [fade, 1], translate: [y, 2] }} />
    <View style={m.style} />
    <Text>{log().join("\n")}</Text>
  </View>
));
