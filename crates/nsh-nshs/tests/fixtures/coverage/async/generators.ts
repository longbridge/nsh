// Generators.

function* range(from: number, to: number): Generator<number> {
  for (let i = from; i < to; i++) {
    if (i % 3 === 0) continue;
    yield i;
  }
}
function* naturals(): Generator<number> {
  let n = 0;
  while (true) {
    yield n;
    n++;
  }
}
function* take<T>(gen: Generator<T>, count: number): Generator<T> {
  let k = 0;
  for (const v of gen) {
    if (k >= count) return;
    yield v;
    k++;
  }
}
function* words(): IterableIterator<string> {
  yield "a";
  const parts = ["b", "c"];
  yield* parts;
  yield* take(letters("xyz"), 2);
  yield "d";
}
function* letters(s: string): Generator<string> {
  const chars: string[] = [];
  for (const ch of s) chars.push(ch);
  let i = 0;
  while (i < chars.length) {
    yield chars[i];
    i++;
  }
}
function* grid(w: number, h: number): Generator<string> {
  outer: for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      if (x > y) continue outer;
      if (y === 3) break outer;
      yield "" + x + y;
    }
  }
}
function* pairs(xs: number[][]): Generator<number> {
  for (const [a, b] of xs) {
    // Statements without yield stay as they are.
    let t = 0;
    for (let i = 0; i < 3; i++) {
      if (i === 2) break;
      t += i;
    }
    yield a * b + t;
  }
}
function* counter(): Generator<number> {
  let c: number = 0;
  const bump = (): number => ++c;
  yield bump();
  yield bump();
  yield c * 10;
}

function join<T>(g: Generator<T>): string {
  let s = "";
  for (const v of g) s += v + " ";
  return s;
}
print(join(range(0, 10)));
print(join(take(naturals(), 5)));
print(join(words()));
print(join(grid(3, 5)));
print(join(pairs([[1, 2], [3, 4]])));
print(join(counter()));

// The iterator protocol.
const g = range(1, 4);
let r = g.next();
while (!r.done) {
  print("next " + r.value);
  r = g.next();
}
print("" + g.next().done);
// Two generators run independently.
const a = naturals();
const b = naturals();
a.next();
a.next();
print("" + a.next().value + " " + b.next().value);

// try / catch across yield.
function fail(n: number): number {
  if (n === 2) throw new RangeError("two");
  return n;
}
function* safe(): Generator<string> {
  for (let i = 0; i < 4; i++) {
    try {
      yield "ok " + fail(i);
      if (i === 3) break;
    } catch (e) {
      yield "caught " + e.message;
    }
  }
  yield "end";
}
let s = "";
for (const x of safe()) s += x + "; ";
print(s);
function* outer(): Generator<number> {
  try {
    yield 1;
    try {
      yield 2;
      throw new TypeError("inner");
    } catch (e) {
      yield 3;
      throw new TypeError("again " + e.message);
    }
  } catch (e2) {
    print("outer caught " + e2.message);
    yield 4;
  }
}
let t = "";
for (const x of outer()) t += x + " ";
print(t);
function* leak(): Generator<number> {
  yield 1;
  fail(2);
}
try {
  for (const x of leak()) print("got " + x);
} catch (e) {
  print("escaped " + e.message);
}
