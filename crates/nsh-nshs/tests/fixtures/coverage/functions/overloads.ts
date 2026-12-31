import { call2 } from "reflect";

// Method overloads (instance, static, virtual, super) and generic overloads.

// 1. Instance & static method overloads, inheritance, virtual dispatch, super.
class Formatter {
  prefix: string;
  constructor(prefix: string) {
    this.prefix = prefix;
  }

  fmt(x: number): string;
  fmt(x: string): number;
  fmt(x: number | string): string | number {
    if (typeof x === "number") return `${this.prefix}:${x}`;
    return x.length;
  }

  static parse(kind: "int", s: string): number;
  static parse(kind: "bool", s: string): boolean;
  static parse(kind: string, s: string): number | boolean {
    if (kind === "int") return Number(s);
    return s === "true";
  }
}

class FancyFormatter extends Formatter {
  fmt(x: number): string;
  fmt(x: string): number;
  fmt(x: number | string): string | number {
    if (typeof x === "number") return `[${super.fmt(x)}]`;
    return super.fmt(x) * 10;
  }
}

const f1: Formatter = new Formatter("v");
const s1: string = f1.fmt(7);
const n1: number = f1.fmt("abcd");
const f2: Formatter = new FancyFormatter("v");
const s2: string = f2.fmt(7);
const n2: number = f2.fmt("abcd");
const p1: number = Formatter.parse("int", "42");
const p2: boolean = Formatter.parse("bool", "true");
console.log(s1, n1, s2, n2, p1 + 1, p2);

// 2. Generic function overloads (with type inference, explicit type args, rest).
function wrap<T>(x: T): T[];
function wrap<T, U>(x: T, y: U): [T, U];
function wrap<T, U = T>(x: T, y?: U): T[] | [T, U] {
  if (y === undefined) return [x];
  const pair: [T, U] = [x, y];
  return pair;
}

const w1: number[] = wrap(10);
const w2: [string, number] = wrap("hi", 3);
const w3: string[] = wrap<string>("ok");
console.log(w1.length, w1[0], w2[0], w2[1], w3[0]);

function sumOrJoin(mode: "sum", ...xs: number[]): number;
function sumOrJoin(mode: "join", ...xs: string[]): string;
function sumOrJoin(mode: string, ...xs: (number | string)[]): number | string {
  if (mode === "sum") {
    let total = 0;
    for (let i = 0; i < xs.length; i++) total += Number(xs[i]);
    return total;
  }
  const parts: string[] = [];
  for (let i = 0; i < xs.length; i++) parts.push(String(xs[i]));
  return parts.join("-");
}
const sj1: number = sumOrJoin("sum", 1, 2, 3, 4);
const sj2: string = sumOrJoin("join", "a", "b", "c");
console.log(sj1, sj2);

// 3. Generic class with overloaded generic & non-generic methods.
class Box<T> {
  items: T[];
  constructor(items: T[]) {
    this.items = items;
  }

  // Non-generic overload + generic overload on a generic class!
  fold(f: (acc: T, x: T) => T): T;
  fold<U>(f: (acc: U, x: T) => U, init: U): U;
  // The implementation sees the callback as `unknown` and calls it through
  // reflection; each overload's result is checked against its return type.
  fold(f: unknown, init?: unknown): unknown {
    let acc: unknown;
    let start = 0;
    if (init !== undefined) {
      acc = init;
    } else {
      acc = this.items[0];
      start = 1;
    }
    for (let i = start; i < this.items.length; i++) {
      acc = call2(f, acc, this.items[i]);
    }
    return acc;
  }

  static of<T>(x: T): Box<T>;
  static of<T>(x: T, y: T): Box<T>;
  static of<T>(x: T, y?: T): Box<T> {
    if (y === undefined) return new Box<T>([x]);
    return new Box<T>([x, y]);
  }
}

const bx = new Box<number>([1, 2, 3, 4]);
const total: number = bx.fold((a, b) => a + b);
const csv: string = bx.fold((acc, x) => (acc === "" ? String(x) : `${acc},${x}`), "");
const b1: Box<string> = Box.of("x");
const b2: Box<number> = Box.of(5, 6);
console.log(total, csv, b1.items.length, b2.items.length, b2.items[1]);

// 4. Prelude built-ins via classes & overloads (Array.from on variable, Array.of, Promise.resolve, Symbol.for).
const like: { length: number } = { length: 4 };
const fromVar: number[] = Array.from(like, (_v, i) => i * 10);
const fromOf: string[] = Array.of("p", "q");
const sFor = Symbol.for("overload-test");
console.log(fromVar.join(","), fromOf.join(":"), Symbol.keyFor(sFor));
Promise.resolve().then(() => {
  console.log("resolved-void");
});
