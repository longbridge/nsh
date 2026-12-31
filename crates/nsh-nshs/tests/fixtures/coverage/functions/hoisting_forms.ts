// Variables without a value yet, `var` and functions of each other.
export {};
function g() {
  let z;
  console.log(z);
  z = 3;
  return z;
}
console.log(g());
let m;
console.log(m);
if (Math.random() < 2) m = "s";
console.log(m);
let k;
k = 5;
console.log(k + 1);
function rk() {
  return k! + 1;
}
console.log(rk());
function c() {
  let q;
  if (Math.random() > 2) q = 1;
  return q;
}
console.log(c());
function a(n: number) {
  if (n > 0) {
    r = n * 2;
  }
  var r: number | undefined;
  return r;
}
console.log(a(2), a(0));
for (var i = 0; i < 2; i++) {
  var t = i * 2;
}
for (var i = 5; i < 7; i++) {
  var t = i;
}
console.log(i, t);
var f = function() {
  return later;
};
var later = "L";
console.log(f());
function loop() {
  for (var j = 0; j < 3; j++) {
    if (j > 0) console.log(prev);
    var prev = j;
  }
  return prev;
}
console.log(loop());
var s: string = "a";
var s: string = s + "b";
console.log(s);
{
  function h() {
    let z!: number;
    console.log(z);
    z = 3;
    return z;
  }
  console.log(h());
  let w!: number;
  console.log(w);
  w = 2;
  console.log(w);
  let o!: {
    a: number;
  };
  console.log(o);
  o = { a: 1 };
  console.log(o.a);
}
{
  console.log(x);
  var x = 5;
  var x = 6;
  console.log(x);
  function h() {
    if (true) {
      var q = 1;
    }
    for (var i = 0; i < 3; i++) {}
    console.log(q, i, z);
    var z = 3;
    return z;
  }
  console.log(h());
}
const even = (n: number): boolean => n === 0 ? true : odd(n - 1);
const odd = (n: number): boolean => n === 0 ? false : even(n - 1);
console.log(even(10));
{
  type State = (c: string) => State | undefined;
  const start: State = (c) => c === "a" ? inA : start;
  const inA: State = (c) => c === "b" ? undefined : inA;
  let s: State | undefined = start;
  let n = 0;
  for (const c of "xxaccb") {
    s = s?.(c);
    n++;
    if (!s) break;
  }
  console.log(n, s);
  type Lst<A> = [A, Lst<A>] | null;
  const l: Lst<string> = ["a", ["b", null]];
  function len<A>(l: Lst<A>): number {
    return l === null ? 0 : 1 + len(l[1]);
  }
  console.log(len(l));
  type Thunk<T> = () => T | Thunk<T>;
  function tramp<T>(t: Thunk<T>): T {
    let r: T | Thunk<T> = t;
    while (typeof r === "function") r = (r as Thunk<T>)();
    return r as T;
  }
  const even = (n: number): boolean | Thunk<boolean> => n === 0 ? true : () => odd(n - 1);
  const odd = (n: number): boolean | Thunk<boolean> => n === 0 ? false : () => even(n - 1);
  console.log(tramp<boolean>(() => even(1001)));
  type Mw = (ctx: {
    n: number;
  }, next: Mw | null) => number;
  const m: Mw = (c, nx) => nx ? nx(c, null) + 1 : c.n;
  console.log(m({ n: 4 }, m));
}
{
  let x: number;
  let f: () => void;
  let o: {
    a: number;
  };
  let u;
  u = 3;
  x = 1;
  f = () => console.log(x);
  o = { a: 1 };
  f();
  console.log(o, u);
  class C {
    a!: number;
    b?: string;
  }
  console.log(new C());
}
try {
  try {
    throw new Error("a");
  } finally {
    console.log("f");
  }
} catch ({ message }) {
  console.log(message);
}
try {
  throw new Error("b", { cause: 1 });
} catch (e) {
  if (e instanceof Error) console.log(e.cause, e.message);
}
try {
  null!.foo;
} catch {
  console.log("c");
}
{
  outer: for (let i = 0; i < 3; i++) {
    for (const j of [1, 2]) {
      if (j === 2) continue outer;
      if (i === 2) break outer;
      console.log(i, j);
    }
  }
  a: {
    console.log("in");
    break a;
  }
}
