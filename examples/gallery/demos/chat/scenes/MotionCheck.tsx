import { Animated, cleanup, createAnimatedValue, Easing, effect, platform, reduceMotion, signal, Text, untracked, View } from "nsh";
import { alpha, Button, colors, terminal, TERMINAL_COLUMN, TERMINAL_ROW } from "../../../ui";
import type { MotionCard } from "../cards";
import { Frame } from "./Frame";

const DOT = terminal ? TERMINAL_COLUMN * 2 : 18;
/** The lane is this much wider than its dot, on each side. */
const EDGE = terminal ? 0 : 4;
const NAME = terminal ? TERMINAL_COLUMN * 16 : 104;
const GAP = terminal ? 0 : 12;
const LAP = 1400;
/** One page, one thread: there, busy code holds up everything. */
const threads = platform.os !== "web";

/** Keeps the app's code from doing anything else for `ms`; gives up where the clock stands still. */
function busy(ms: number) {
  const until = performance.now() + ms;
  let last = 0;
  let still = 0;
  for (;;) {
    for (let i = 0; i < 10_000; i++);
    const now = performance.now();
    still = now === last ? still + 1 : 0;
    if (now >= until || still > 200) return;
    last = now;
  }
}

/** One dot moved by the platform, one by a signal written each frame: keep the code busy and only one stops. */
export function MotionCheck(props: { card: MotionCard }) {
  const { card } = props;
  const width = signal(0);
  const playing = signal(false);
  const held = signal(false);
  const native = createAnimatedValue(0);
  const scripted = signal(0);
  let frame = 0;
  effect(() => {
    if (!playing()) return;
    native.set(0);
    // There and back for as long as it plays, with no turn that asks the code.
    const lap = (toValue: number) => Animated.timing(native, { toValue, duration: LAP, easing: Easing.inOut(Easing.quad) });
    const laps = Animated.loop(Animated.sequence([lap(1), lap(0)]));
    laps.start();
    const began = performance.now();
    const step = () => {
      const t = ((performance.now() - began) / LAP) % 2;
      const p = t < 1 ? t : 2 - t;
      scripted.set(p < 0.5 ? 2 * p * p : 1 - 2 * (1 - p) * (1 - p));
      frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
    return () => {
      laps.stop();
      cancelAnimationFrame(frame);
    };
  });
  cleanup(() => playing.set(false));
  const block = () => {
    held.set(true);
    // The button says so before the code stops listening.
    setTimeout(() => {
      busy(1000);
      held.set(false);
    }, 60);
  };
  const lane = (label: string, x: Parameters<typeof View>[0]["style"], tint: () => string) => (
    <View style={{ flexDirection: "row", alignItems: "center", gap: GAP }}>
      <Text style={{ width: NAME, fontSize: 13, color: colors.muted }}>{label}</Text>
      <View style={{ flex: 1, height: terminal ? TERMINAL_ROW : DOT + 2 * EDGE, borderRadius: terminal ? 0 : DOT / 2 + EDGE, backgroundColor: terminal ? colors.inset : alpha(colors.text, 0.05), padding: EDGE }}>
        <View style={[{ width: DOT, height: terminal ? TERMINAL_ROW : DOT, borderRadius: terminal ? 0 : DOT / 2, backgroundColor: tint() }, x]} />
      </View>
    </View>
  );
  const room = () => Math.max(0, width() - NAME - GAP - DOT - 2 * EDGE);
  return (
    <Frame title="Two dots, one path" note={threads ? "Play, then keep the code busy" : "In a browser both share the page's one thread"} fresh={card.fresh}>
      <View onLayout={(e) => width.set(e.bounds.size.width)} style={{ gap: terminal ? 0 : 8 }}>
        {lane("Animated value", { translate: [native.interpolate({ inputRange: [0, 1], outputRange: [0, room()] }), 0] }, () => colors.accent)}
        {lane("A signal in JS", { translate: [scripted() * room(), 0] }, () => (held() ? colors.warn : terminal ? colors.info : colors.faint))}
      </View>
      <If when={!reduceMotion()} else={<Text style={{ fontSize: 13, color: colors.muted }}>Your device asks for less motion, so these stay still.</Text>}>
        <View style={{ flexDirection: "row", gap: 8 }}>
          <Button label={playing() ? "Stop" : "Play"} accessibilityLabel={playing() ? "Stop the dots" : "Play the dots"} size="small" variant="secondary" onPress={() => playing.set(!untracked(playing))} />
          <If when={threads}>
            <Button label={held() ? "Busy…" : "Keep JS busy for 1 s"} size="small" variant="secondary" disabled={!playing() || held()} onPress={block} />
          </If>
        </View>
      </If>
    </Frame>
  );
}
