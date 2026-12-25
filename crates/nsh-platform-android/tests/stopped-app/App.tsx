import { createMotion, host, mount, signal, Text, View } from "nsh";

/** The app of `StoppedAppRegression`, twice: views that turn, fade and move, then a page where nothing does. */
const moving = (host.params as { moving?: boolean } | undefined)?.moving === true;

function Turning() {
  const turn = createMotion({
    enter: { keyframes: { rotate: [0, 360] }, duration: 900, easing: "linear", iterations: "infinite", ignoreReduceMotion: true },
  });
  return <View class="bg-red-500" style={{ width: 24, height: 24, ...turn.style }} />;
}

function Fading() {
  const fade = createMotion({
    enter: {
      keyframes: { opacity: [0.8, 0.1], scale: [0.9, 0.4], translateX: [10, 60] },
      duration: 700,
      iterations: "infinite",
      direction: "alternate",
      ignoreReduceMotion: true,
    },
  });
  return <View class="bg-blue-500" style={{ width: 24, height: 24, ...fade.style }} />;
}

function Answer(props: { n: number }) {
  return (
    <View class="rounded-lg bg-zinc-200 p-2">
      <Text>{`Answer ${props.n}`}</Text>
    </View>
  );
}

const rows = Array.from({ length: 40 }, (_, i) => i);
const shown = signal(true);

mount(() => (
  <View testID={moving ? "moving" : "still"} class="flex-1 flex-row flex-wrap gap-1 bg-white">
    <If when={shown()}>{rows.map((n) => (moving ? n % 2 ? <Turning /> : <Fading /> : <Answer n={n} />))}</If>
  </View>
));
