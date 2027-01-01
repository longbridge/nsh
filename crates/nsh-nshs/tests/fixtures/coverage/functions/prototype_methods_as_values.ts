// Methods of built-in classes as values.
export {};
const slice = Array.prototype.slice;
console.log(slice.call([
  1,
  2,
  3
], 1));
{
  const { slice, map } = Array.prototype;
  console.log(slice.call([
    1,
    2,
    3
  ], 1), map.call([1, 2], (x: any) => x + 1));
}
const up = String.prototype.toUpperCase;
console.log(up.call("abc"));
console.log(["a"].map((s) => up.call(s)), up.name);
const up2 = "x".toUpperCase.bind("abc");
console.log(up2());
const push = Array.prototype.push;
const xs = [1];
push.apply(xs, [2, 3]);
console.log(xs);
const g = Map.prototype.get;
console.log(g.call(new Map([["a", 1]]), "a"));
class A {
  x = 1;
  m(k: number) {
    return this.x + k;
  }
  r(...a: number[]) {
    return a.length + this.x;
  }
}
class B extends A {
  m(k: number) {
    return A.prototype.m.call(this, k) * 10;
  }
}
const m = A.prototype.m;
console.log(m.call(new A(), 3), m.call(new B(), 3), new B().m(1));
const r = B.prototype.r;
console.log(r.call(new B(), 1, 2), typeof r);
const b = m.bind(new A());
console.log(b(5));
try {
  m(1);
} catch (e) {
  console.log(e instanceof TypeError);
}
const own = Object.prototype.hasOwnProperty;
console.log(own.call({ a: 1 }, "a"));
const uncurried = Function.prototype.call.bind(Array.prototype.slice) as (xs: number[], n: number) => number[];
console.log(uncurried([
  1,
  2,
  3
], 1));
console.log(["a", "b"].map(String.prototype.toUpperCase.call, String.prototype.toUpperCase));
const lens: (() => string)[] = [String.prototype.trim, String.prototype.toLowerCase];
console.log(lens.map((f) => f.call("  Q ")));
console.log("x".trim.call("  y "), [].concat.call([1], [2]));
const cc = [3, 1].concat;
console.log(typeof cc);
const cb = [3, 1].concat.bind([9]);
console.log(cb([1, 2], 3));
{
  const xs = [
    3,
    1,
    2
  ];
  const push = xs.push.bind(xs);
  push(9);
  console.log(xs);
  const inc = xs.includes.bind(xs);
  console.log([1, 7].map((v) => inc(v)));
  const m = xs.map.bind(xs);
  console.log(m((x) => x * 2));
  const j = xs.join.bind(xs, "-");
  console.log(j());
}
{
  const xs = [
    3,
    1,
    2
  ];
  console.log(typeof xs.map, typeof "a".at, !!xs.flat);
  if (xs.at) console.log("at");
  const has = [1, 2].filter(xs.includes, xs);
  console.log(has);
}
{
  const up = "abc".toUpperCase;
  console.log(up.call("xyz"));
  const { slice } = "hello";
  console.log(slice.call("world", 1, 3));
  const f = "abc".charCodeAt;
  console.log(f.apply("b", [0]));
}
{
  const xs = [
    3,
    1,
    2
  ];
  const m = xs.map;
  console.log(m.call(xs, (x: number) => x * 2));
  const s = xs.slice;
  console.log(s.call([
    5,
    6,
    7
  ], 1));
  const fm = new Map([[1, "a"]]).get;
  console.log(typeof fm);
}
{
  const xs = [
    3,
    1,
    2
  ];
  const m = xs.map;
  console.log(typeof m, m.call(xs, (x: number) => x * 2));
  const push = xs.push.bind(xs);
  push(9);
  console.log(xs);
  const up = "abc".toUpperCase;
  console.log(up.call("xyz"));
  const inc = xs.includes.bind(xs);
  console.log([1, 7].map((v) => inc(v)));
  const has = [1, 2].filter(xs.includes, xs);
  console.log(has);
  const { slice } = "hello";
  console.log(slice.call("world", 1, 3));
  console.log(["a", "b"].map(String.prototype.toUpperCase.call, String.prototype.toUpperCase));
}
{
  const m = [
    1,
    2,
    3
  ].map;
  const j = ["a", "b"].join.bind(["c", "d"]);
  console.log(j("+"));
  const up = "x".toUpperCase.bind("abc");
  console.log(up());
  const log = console.log.bind(console, "pre");
  log(1, 2);
  const push = ([] as number[]).push;
  console.log(typeof push, typeof m);
  ["1", "2"].map(Number).forEach((x) => console.log(x));
  console.log(["a", "b"].map(String.prototype.toUpperCase.call, String.prototype.toUpperCase as any).length);
}
{
  const xs = [3, 1];
  const push = xs.concat;
  const j = [1, 2].join;
  console.log(typeof push, typeof j);
  const len = "abc".indexOf;
  console.log(typeof len);
}
{
  const xs = [1];
  const p: {
    push: (n: number) => number;
  } = { push: xs.push.bind(xs) };
  console.log(p.push(3), xs);
}
{
  const xs = [1];
  const f: (n: number) => number = xs.push;
  const p: {
    join: (s: string) => string;
  } = [1, 2];
  console.log(p.join("-"));
}
{
  interface Str {
    charAt(i: number): string;
    slice: (a: number, b: number) => string;
    length: number;
  }
  const s: Str = "hello";
  console.log(s.charAt(1), s.slice(1, 3), s.length);
  interface Seq<T> {
    forEach(f: (x: T) => void): void;
    map: (f: (x: T) => T) => T[];
    push(x: T): number;
    indexOf(x: T): number;
  }
  const q: Seq<number> = [
    3,
    1,
    2
  ];
  q.push(9);
  q.forEach((x) => console.log(x));
  console.log(q.map((x) => x * 2), q.indexOf(9));
}
