// Symbols and the iteration protocol.

const s1 = Symbol("id");
const s2 = Symbol("id");
const s3: symbol = Symbol();
print(s1.toString() + " " + s3.toString() + " " + (s1 === s2) + " " + (s1 === s1) + " " + typeof s1 + " " + s1.description);

// `[Symbol.iterator]` makes a class iterable.
class Range {
  constructor(
    private from: number,
    private to: number,
  ) {}
  *[Symbol.iterator](): Generator<number> {
    for (let i = this.from; i < this.to; i++) yield i;
  }
}
let out = "";
for (const x of new Range(2, 6)) out += x + " ";
print(out);

// An iterator object with `next()`.
class Countdown {
  constructor(private n: number) {}
  next(): IteratorResult<number> {
    if (this.n <= 0) return { value: undefined, done: true };
    this.n--;
    return { value: this.n + 1, done: false };
  }
}
class Rocket {
  [Symbol.iterator](): Countdown {
    return new Countdown(3);
  }
}
let launch = "";
for (const t of new Rocket()) launch += t + "... ";
print(launch + "liftoff");
for (const t of new Countdown(2)) print("direct " + t);
