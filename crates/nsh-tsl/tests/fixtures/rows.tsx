// Rows made, moved, removed and collected (`runtime/rt.ts`): each press of
// the first view changes the rows, and says what they should be.
import { mount, signal, Text, View } from "nsh";

const rows = signal<string[]>(["a", "b", "c", "d", "e", "f"]);
const said = signal("");

let seed = 7;
const random = (n: number): number => {
  seed = (seed * 1103515245 + 12345) % 2147483648;
  return Math.floor((seed / 2147483648) * n);
};

let made = 0;
let step = 0;
function change(): void {
  const next = [...rows()];
  step++;
  if (step === 1) {
    // Swapped.
    [next[1], next[4]] = [next[4], next[1]];
  } else if (step === 2) {
    // The last goes first.
    const last = next.pop();
    if (last !== undefined) next.unshift(last);
  } else if (step === 3) {
    // Twice the same key.
    next.push("a", "a", "b");
  } else if (step === 4) {
    next.length = 0;
  } else if (step % 25 === 12) {
    // Many, in any order, some of them there before and some twice.
    next.length = 0;
    for (let i = 0; i < 60; i++) next.push(`n${random(80)}`);
  } else if (step % 25 > 12 && step % 25 < 16) {
    // Scrolled.
    next.splice(0, 3);
    for (let i = 0; i < 3; i++) next.push(`n${random(80)}`);
  } else {
    for (let i = random(4); i > 0; i--) next.splice(random(next.length + 1), 0, `n${made++ % 40}`);
    for (let i = random(4); i > 0 && next.length > 0; i--) next.splice(random(next.length), 1);
    for (let i = random(4); i > 0 && next.length > 1; i--) {
      const row = next.splice(random(next.length), 1)[0];
      next.splice(random(next.length + 1), 0, row);
    }
  }
  rows.set(next);
  said.set(next.join(" "));
}

mount(() => (
  <View>
    <View onPress={change} />
    <Text>{said()}</Text>
    <View>
      <Text>before</Text>
      <Each of={rows()}>
        {(row) => (
          <View onPress={() => {}} style={{ width: 10 }}>
            <Text>{row()}</Text>
          </View>
        )}
      </Each>
      <Text>after</Text>
    </View>
  </View>
));
