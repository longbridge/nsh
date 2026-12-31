import { AnimatedValue, mount, signal, Text, View } from "nsh";
import { Chat } from "../../demos/Chat";
import type { Ask } from "../../demos/chat/local";

// The AI Chat demo with what no view says of it: the timers it has waiting,
// the animations it started, the local CLIs it runs and what it asked them.
// The CLIs are played here: no process starts.
const timers = new Set<number>();
let moves = 0;
let loops = 0;
const { setTimeout: later, clearTimeout: never, setInterval: every, clearInterval: stop } = globalThis;
globalThis.setTimeout = ((run: () => void, ms?: number) => {
  const id = later(() => {
    timers.delete(id);
    run();
  }, ms);
  timers.add(id);
  return id;
}) as typeof setTimeout;
globalThis.setInterval = ((run: () => void, ms?: number) => {
  const id = every(run, ms);
  timers.add(id);
  return id;
}) as typeof setInterval;
globalThis.clearTimeout = ((id: number) => (timers.delete(id), never(id))) as typeof clearTimeout;
globalThis.clearInterval = ((id: number) => (timers.delete(id), stop(id))) as typeof clearInterval;
const { timing, spring, keyframes } = AnimatedValue.prototype;
AnimatedValue.prototype.timing = function (...a) {
  moves++;
  return timing.apply(this, a);
};
AnimatedValue.prototype.spring = function (...a) {
  moves++;
  return spring.apply(this, a);
};
AnimatedValue.prototype.keyframes = function (...a) {
  if (a[1]?.iterations === "infinite") loops++;
  else moves++;
  return keyframes.apply(this, a);
};

const running = new Set<number>();
const asked = signal<string[]>([]);
const ask: Ask = (_, prompt, text, done) => {
  asked.update((list) => [...list, prompt.slice(prompt.indexOf("\n\n") + 2)]);
  const n = asked().length;
  running.add(n);
  const say = later(() => text(`Answer ${n}.`), 400);
  const end = later(() => {
    running.delete(n);
    done();
  }, 1500);
  return () => {
    never(say);
    never(end);
    running.delete(n);
  };
};

const here = signal(true);
const counts = signal("");
mount(() => {
  every(() => counts.set(`Timers ${timers.size} moves ${moves} loops ${loops} CLIs ${running.size}`), 20);
  return (
    <View class="flex-1 bg-background">
      <View class="flex-1">
        <If when={here()}>
          <Chat ask={ask} />
        </If>
      </View>
      <View role="button" accessibilityLabel="Leave the demo" onPress={() => here.set(false)}>
        <Text>Leave</Text>
      </View>
      <Text testID="counts">{counts()}</Text>
      <Each of={asked()}>{(p, i) => <Text testID={`asked-${i() + 1}`}>{p()}</Text>}</Each>
    </View>
  );
});
