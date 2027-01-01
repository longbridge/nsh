// A function converted to another signature is the same function, and how
// functions are shown.
// identity of functions through other signatures
type H = (e: number, more: string) => void;
const calls: string[] = [];
const onA = () => {
  calls.push("a");
};
function onB(e: number) {
  calls.push("b" + e);
}
const listeners = new Set<H>();
const list: H[] = [];
function add(h: H) {
  listeners.add(h);
  list.push(h);
}
function remove(h: H) {
  const had = listeners.delete(h);
  const i = list.indexOf(h);
  if (i >= 0) list.splice(i, 1);
  return had && i >= 0;
}
add(onA);
add(onB);
add(onA);
console.log(listeners.size, list.length);
console.log(remove(onA), listeners.size, list.length);
for (const h of listeners) h(1, "");
console.log(calls.join());
interface P {
  f: (x: number) => boolean;
}
const p: P = { f: () => true };
console.log(p.f === p.f, p.f(1));
const u: unknown = onB;
const h1: H = onB;
console.log(u === h1, h1 === onB);
const m = new Map<H, string>([
  [onA, "A"],
  [onB, "B"],
]);
console.log(m.get(onA), m.get(onB));
const any1: any = onA;
const back: () => void = any1;
console.log(back === onA, back.name);
// functions shown
async function af() {}
function* gf() {
  yield 1;
}
async function* agf() {
  yield 1;
}
console.log(af, gf, agf, [onA, () => 1], { onB, m() {}, k: (): number => 1 });
const fp = Object.assign(() => 1, { a: 1, b: "x" });
console.log(fp, { fp }, typeof fp, fp.name, fp.length);
function C(p: { x: number }) {
  return p.x;
}
C.displayName = "CC";
C.defaults = { x: 1 };
C.count = 0;
console.log(C(C.defaults), C.displayName, C.count, C.name, C.length);
C.count += 2;
console.log(C, C.count);
const { a = () => 1 } = {} as { a?: () => number };
console.log(a.name);
class K {
  static make = () => new K();
  #p = () => 1;
  get p() {
    return this.#p.name;
  }
  handler = function () {};
  async am() {}
}
console.log(K.make.name, new K().p, new K().handler.name, new K().am);
