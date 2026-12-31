// Function values whose result converts to the expected result type with
// another representation (`boolean` for `boolean | undefined`).
interface Ev { x: number }
interface Props { onStart?: (e: Ev) => boolean | undefined; label?: string }
function use(p: Props): string {
  return String(p.onStart?.({ x: 1 }));
}
const wants = (e: Ev) => e.x > 0;
console.log(use({ onStart: wants }));
function track() {
  return { onStart: wants };
}
console.log(use({ ...track(), label: "a" }));
const f: (e: Ev) => boolean | undefined = wants;
console.log(f({ x: -1 }));
