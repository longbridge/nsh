import { AnimatedValue, mount, signal, Text, View } from "nsh";
import { Mascot } from "../../demos/chat/mark";

// The AI Chat mascot with what no view says of it: how many timers it has
// waiting, and how often its eyes went round in circles (three turns, for
// each of two eyes on two axes).
const timers = signal(0);
const circles = signal(0);
const waiting = new Set<number>();
const { setTimeout: later, clearTimeout: never } = globalThis;
globalThis.setTimeout = ((run: () => void, ms?: number) => {
  const id = later(() => {
    waiting.delete(id);
    timers.set(waiting.size);
    run();
  }, ms);
  waiting.add(id);
  timers.set(waiting.size);
  return id;
}) as typeof setTimeout;
globalThis.clearTimeout = ((id: number) => {
  waiting.delete(id);
  timers.set(waiting.size);
  never(id);
}) as typeof clearTimeout;
const { keyframes } = AnimatedValue.prototype;
AnimatedValue.prototype.keyframes = function (frames, options) {
  if (options?.iterations === 3) circles.update((n) => n + 1);
  return keyframes.call(this, frames, options);
};

mount(() => (
  <View class="flex-1 bg-background p-4">
    <Mascot ref={() => {}} />
    <Text class="text-foreground">{`Timers ${timers()}`}</Text>
    <Text class="text-foreground">{`Circles ${circles()}`}</Text>
  </View>
));
