// The focus timer of the reply, running: `timerCode.ts` is its source as the
// reply shows it. Its state is kept apart from the views, so the panel, the
// card and a sheet show one timer, and a new version changes what is on
// screen while it goes on counting.
import { Canvas, createAnimatedValue, createMotion, Easing, effect, type JSX, LayoutAnimation, reduceMotion, signal, Text, token, untracked, View, type ViewRef } from "nsh";
import { follow, motion, terminal } from "../../ui";
import type { Feature } from "./timerCode";

const MINUTES = [5, 15, 25];
const BREAK = 5;
const GOAL = [1, 2, 3, 4];

export type Timer = ReturnType<typeof createTimer>;

/** The state of one timer; `features` says which version it runs as. `dispose` stops it for good. */
export function createTimer(features: () => readonly Feature[]) {
  const has = (f: Feature) => untracked(features).includes(f);
  const minutes = signal(25);
  const left = signal(25 * 60);
  const running = signal(false);
  const resting = signal(false);
  const sessions = signal(0);
  const ring = createAnimatedValue(1);
  let end = 0;
  let tick: number | undefined;

  const total = () => (resting() ? BREAK : minutes()) * 60;
  const pause = () => {
    clearInterval(tick);
    ring.stop();
    running.set(false);
  };
  const reset = () => {
    pause();
    left.set(total());
    ring.timing(1, { duration: 240 });
  };
  const rest = (on: boolean) => {
    resting.set(on);
    reset();
  };
  const finish = () => {
    if (has("sessions") && !resting()) sessions.update((n) => n + 1);
    if (has("break")) rest(!resting());
    else reset();
  };
  const start = () => {
    end = Date.now() + left() * 1000;
    running.set(true);
    // The ring empties natively; JS only counts the seconds.
    ring.timing(0, { duration: left() * 1000, easing: Easing.linear });
    tick = setInterval(() => {
      left.set(Math.max(0, Math.ceil((end - Date.now()) / 1000)));
      if (left() === 0) finish();
    }, 250);
  };
  const choose = (value: number) => {
    minutes.set(value);
    rest(false);
  };
  /** Another version runs it now. One without a break has no use for the rest of one: it stands at the start of a session. */
  const fit = () => {
    if (untracked(resting) && !has("break")) rest(false);
  };
  return { features, fit, minutes, left, running, resting, sessions, ring, start, pause, reset, rest, choose, dispose: () => clearInterval(tick) };
}

function Pill(props: { label: string; on?: boolean; onPress: () => void }) {
  return (
    <View
      onPress={props.onPress}
      role="button"
      accessibilityState={{ selected: props.on }}
      class={`rounded-full px-3.5 py-2 transition duration-200 active:scale-[0.97] focus-visible:outline-2 focus-visible:outline-ring ${props.on ? "bg-accent" : "hover:bg-accent/50"}`}
    >
      <Text class={`text-sm tabular-nums ${props.on ? "text-foreground" : "text-muted-foreground"}`}>{props.label}</Text>
    </View>
  );
}

/** What a version added, coming in where it stands; what was there at first does not. */
function Added(props: { still: boolean; class: string; children: JSX.Element }) {
  const m = createMotion(props.still ? {} : { enter: { duration: 360, delay: 120, easing: Easing.out(Easing.cubic), keyframes: { opacity: [0, 1], translateY: [-6, 0] } } });
  return (
    <View class={props.class} style={m.style}>
      {props.children}
    </View>
  );
}

export function FocusTimer(props: { timer: Timer }) {
  const t = props.timer;
  const has = (f: Feature) => t.features().includes(f);
  let root: ViewRef | undefined;
  // Only this view's own frames move: a reply may be writing beside it.
  let settled = false;
  effect(() => {
    t.features();
    if (settled && !reduceMotion()) root?.animateLayout({ type: "bezier", bezier: [0.22, 1, 0.36, 1], duration: 360 } as Parameters<typeof LayoutAnimation.configureNext>[0]["update"]);
    settled = true;
  });
  const still = () => !settled;
  const calm = follow(() => (has("calm") ? 1 : 0), motion.settle);
  const clock = () => `${Math.floor(t.left() / 60)}:${String(t.left() % 60).padStart(2, "0")}`;
  const sweep = t.ring.interpolate({ inputRange: [0, 1], outputRange: [-Math.PI / 2, Math.PI * 1.5] });
  const fill = () => (has("calm") ? "bg-chart-2" : "bg-primary");
  return (
    <View ref={root} class="w-full max-w-80 items-center gap-5 self-center">
      <If when={has("break")}>
        <Added still={still()} class="flex-row gap-1">
          <Pill label="Focus" on={!t.resting()} onPress={() => t.rest(false)} />
          <Pill label="Break" on={t.resting()} onPress={() => t.rest(true)} />
        </Added>
      </If>
      <View class={terminal ? "items-center" : "size-48 items-center justify-center"}>
        <If when={!terminal}>
          <Canvas
            class="absolute inset-0"
            draw={(cx, { width }) => {
              const r = width / 2;
              cx.lineWidth = 10;
              cx.lineCap = "round";
              cx.strokeStyle = token("accent");
              cx.beginPath();
              cx.arc(r, r, r - 5, 0, Math.PI * 2);
              cx.stroke();
              cx.strokeStyle = calm.interpolate({ inputRange: [0, 1], outputRange: [token("primary"), token("chart-2")] });
              cx.beginPath();
              cx.arc(r, r, r - 5, -Math.PI / 2, sweep);
              cx.stroke();
            }}
          />
        </If>
        <Text class="text-5xl font-semibold tabular-nums text-foreground">{clock()}</Text>
      </View>
      <View class="flex-row gap-1">
        <Each of={MINUTES}>{(value) => <Pill label={`${value()} min`} on={t.minutes() === value()} onPress={() => t.choose(value())} />}</Each>
      </View>
      <View class="flex-row items-center gap-2">
        <View
          onPress={() => (t.running() ? t.pause() : t.start())}
          role="button"
          class={`w-32 items-center rounded-full ${fill()} py-2 transition duration-200 hover:opacity-90 active:scale-[0.97] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring`}
        >
          <Text class="text-base font-medium text-primary-foreground">{t.running() ? "Pause" : "Start"}</Text>
        </View>
        <Pill label="Reset" onPress={t.reset} />
      </View>
      <If when={has("sessions")}>
        <Added still={still()} class="w-full flex-row items-center gap-2 border-t border-border pt-4">
          <Text class="flex-1 text-sm text-muted-foreground">Today</Text>
          <Each of={GOAL}>{(n) => <View class={`size-2.5 rounded-full transition-colors duration-300 ${t.sessions() >= n() ? fill() : "bg-accent"}`} />}</Each>
          <Text class="pl-1 text-sm tabular-nums text-foreground">{t.sessions()} done</Text>
        </Added>
      </If>
    </View>
  );
}
