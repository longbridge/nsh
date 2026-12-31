// Functions with a `this` parameter.
export {};
function area(this: {
  w: number;
  h: number;
}, k: number): number {
  return this.w * this.h * k;
}
const f = area;
const o = {
  w: 2,
  h: 3,
  area
};
console.log(o.area(2), f.call(o, 3));
const fs = [area];
console.log(fs[0].apply(o, [1]), fs.map((g) => g.bind(o)(10)));
class R {
  constructor(public w: number, public h: number) {}
  area = area;
}
console.log(new R(3, 4).area(1));
interface Has {
  w: number;
  h: number;
  area(this: {
    w: number;
    h: number;
  }, k: number): number;
}
const h: Has = o;
console.log(h.area(5));
{
  function greet(this: {
    name: string;
  }, a: string, b = "!", ...more: number[]): string {
    return a + this.name + b + more.length;
  }
  const o = {
    name: "o",
    greet
  };
  try {
    console.log(o.greet("hi "));
  } catch (e) {
    console.log(String(e));
  }
  try {
    console.log(o.greet("hi ", "?"));
  } catch (e) {
    console.log(String(e));
  }
}
{
  function add(this: any, a: number, b: number) {
    return a + b;
  }
  const f = (a: number, b: number) => a * b;
  console.log(add.call(null, 1, 2), add.apply(null, [3, 4]), add.bind(null, 5)(6), f.call(undefined, 2, 3), f.bind(null, 2, 5)());
  class P {
    n = 4;
    get() {
      return this.n;
    }
  }
  const q = new P();
  q.n = 9;
  console.log(P.prototype.get.call(q as any));
  const h: (...xs: number[]) => number = (...xs) => xs.length;
  console.log(h.apply(null, [
    1,
    2,
    3
  ]), h.bind(null, 1)(2));
}
{
  const f = (a: number, b: number) => a * b;
  function g(this: void, a: string) {
    return a;
  }
  console.log(f.call(undefined, 2, 3), f.bind(null, 2, 5)(), f.bind(null, 2)(4), g.call(undefined, "x"), f.apply(null, [2, 9]));
  class P {
    n = 4;
    get() {
      return this.n;
    }
  }
  const q = new P();
  q.n = 9;
  console.log(P.prototype.get.call(q as any));
  const h: (...xs: number[]) => number = (...xs) => xs.length;
  console.log(h.apply(null, [
    1,
    2,
    3
  ]), h.bind(null, 1)(2));
  const p = new P();
  const m = p.get.bind(p);
  p.n = 7;
  console.log(m(), p.get.call(p));
  setTimeout(p.get.bind(p), 0);
  const bs = [f, f].map((x) => x.bind(null, 3));
  console.log(bs[1](3));
}
function deb(fn: (...a: any[]) => void) {
  let n = 0;
  return function(this: any, ...args: any[]) {
    n++;
    fn.apply(this, args);
    return n;
  };
}
const d = deb((x) => console.log("d", x));
console.log(d(1), d.call({}, 2));
const who = function(this: {
  n: number;
}, k: number) {
  return this.n + k;
};
console.log(who.call({ n: 5 }, 1), who.bind({ n: 7 }, 3)());
const logged = deb(function(this: {
  id: number;
}, x: number) {
  console.log(this.id, x);
});
logged.call({ id: 42 }, 8);
function outer() {
  function inner(this: any, a: number) {
    return [this, a];
  }
  return [inner.call("s", 1), inner(2)];
}
console.log(outer());
class Btn {
  n = 1;
  onClick() {
    this.n++;
    return this.n;
  }
  hook() {
    return this.onClick.bind(this);
  }
  all() {
    return this.onClick.call(this) + this.onClick.apply(this);
  }
}
const b = new Btn();
const k = b.hook();
k();
console.log(k(), b.all(), b.n);
const c2 = new Btn();
c2.n = 100;
console.log(b.onClick.call(c2), b.onClick.bind(c2)(), b.n);
const anyf: any = (a: number, z: number) => a - z;
console.log(anyf.call(null, 5, 2), anyf.apply(null, [9, 1]), anyf.bind(null, 10)(4));
const nums = [
  4,
  9,
  2
];
console.log(Math.max.apply(null, nums), Math.max.call(null, 1, 7));
const all: number[] = [1];
all.push.apply(all, nums);
console.log(all);
function id<T>(x: T): T {
  return x;
}
console.log(id.call(null, "g"));
function first<T>(this: T[], i: number): T {
  return this[i];
}
console.log(first.call(["a", "b"], 1));
console.log(Array.prototype.slice.call(nums, 1), [].concat.call([1], [2]), String.prototype.toUpperCase.call("x"));
const opt = (a: number, b = 10, ...r: string[]) => a + b + r.join();
console.log(opt.bind(null, 1)(), opt.bind(null, 1, 2)("q", "w"), opt.bind(null, 1, 2, "z")("y"), opt.call(null, 3));
let evals = 0;
const get = () => {
  evals++;
  return (x: number) => x;
};
const bb = get().bind(null, 6);
bb();
bb();
console.log(evals, bb());
type Callable = {
  call(x: number): string;
};
const own: Callable = { call: (x) => "own" + x };
console.log(own.call(4));
console.log({}.toString.call([]), {}.hasOwnProperty.call({ a: 1 }, "a"), "".trim.call("  z "));
{
  interface O {
    n: number;
    f(this: O): number;
  }
  const o: O = {
    n: 3,
    f() {
      return this.n;
    }
  };
  console.log(o.f());
  function g(this: {
    z: number;
  }, a: number) {
    return this.z + a;
  }
  console.log(g.call({ z: 1 }, 2), g.bind({ z: 5 })(1), g.apply({ z: 2 }, [2]));
}
