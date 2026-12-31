// Calls of known closures that may be inlined must keep their meaning.

function compose(f: (x: number) => number, g: (x: number) => number): (x: number) => number {
  return (x: number): number => g(f(x));
}
const inc = (x: number): number => x + 1;
const dbl = (x: number): number => x * 2;
const h = compose(inc, dbl);
let acc: number = 0;
for (let i: number = 0; i < 5; i++) {
  acc = h(acc + i);
}
print("compose: " + acc);

// A captured variable that changes after the closure is created (boxed).
let base: number = 10;
const addBase = (x: number): number => x + base;
print("before: " + addBase(1));
base = 20;
print("after: " + addBase(1));

// A closure variable that is reassigned is not a known closure.
let op = (x: number): number => x + 100;
let r1 = op(1);
op = (x: number): number => x - 100;
print("reassigned: " + r1 + " " + op(1));

// A closure that may fail keeps its frame in the stack trace.
function divider(d: number): (x: number) => number {
  return (x: number): number => {
    if (d === 0) throw new RangeError("division by zero");
    return x / d;
  };
}
const byZero = divider(0);
try {
  print("" + byZero(5));
} catch (e) {
  print(e.name + ": " + e.message);
  print(e.stack);
}

// Closures that allocate, and nested captures.
class Pt {
  constructor(public x: number, public y: number) {}
}
function maker(dx: number): (p: Pt) => Pt {
  return (p: Pt): Pt => new Pt(p.x + dx, p.y);
}
const shift = maker(1.5);
let p = new Pt(0, 2);
for (let i: number = 0; i < 4; i++) {
  p = shift(p);
}
print("pt: " + p.x + "," + p.y);
function adder(a: number): (b: number) => (c: number) => number {
  return (b: number): ((c: number) => number) => (c: number): number => a + b + c;
}
print("nested: " + adder(1)(20)(300));
