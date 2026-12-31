// Generic functions as values.
export {};
function mk(n: number) {
  const f = <T>(x: T) => ({
    x,
    n
  });
  return {
    f,
    n
  };
}
const m = mk(4);
console.log(m.f(1).n, m.f("a").x.length);
const o: {
  f: (x: number) => number;
} = { f: <T>(x: T) => x };
console.log(o.f(3), typeof (<T>(x: T) => x));
const any1: any = <T>(x: T) => [x];
console.log(any1("q"), typeof any1);
const un: unknown = <T>(x: T) => x;
if (typeof un === "function") console.log("fn");
const h = <T>(x: T) => ({ v: x });
const held = { h };
const strs = held.h("abc");
console.log(strs.v.length, [1, 2].map(held.h)[0].v, held.h<number>(4).v.toFixed(1));
const p: {
  h: (s: string) => {
    v: string;
  };
} = held;
console.log(p.h("z").v);
let sw: ((x: string) => string) | null = null;
sw = <T>(x: T) => x;
console.log(sw("sw"));
{
  function o(k: number) {
    function g<T>(x: T): [T, number] {
      return [x, k];
    }
    const h = g<number>;
    return [[1, 2].map(g), h(3)];
  }
  console.log(o(5));
}
{
  function id<T>(x: T): T {
    return x;
  }
  const f: typeof id = id;
  console.log(f(1), f("a"));
}
{
  function id<T>(x: T): T {
    return x;
  }
  const g: typeof id = id;
  console.log(g(3).toFixed(1), g("s").length);
  const o: {
    f: typeof id;
  } = { f: id };
  console.log(o.f([1]).length);
  function use(h: typeof id) {
    return h(1) + h("a").length;
  }
  console.log(use(id));
  const h: <T>(x: T) => T[] = (x) => [x];
  console.log(h(1), h("q"));
}
{
  function id<T>(x: T): T {
    return x;
  }
  const g: typeof id = id;
  console.log(g(3).toFixed(1), g("s").length);
}
{
  function id<T>(x: T): T {
    return x;
  }
  const o: {
    f: typeof id;
  } = { f: id };
  console.log(o.f([1]).length);
  function use(h: typeof id) {
    return h(1) + h("a").length;
  }
  console.log(use(id));
}
{
  const h: <T>(x: T) => T[] = (x) => [x];
  console.log(h(1), h("q"));
}
{
  function id<T>(x: T): T {
    return x;
  }
  type F = typeof id;
  const g: F = id;
  const n: number = g(3);
  console.log(n + 1, g("s").length);
  const f2: <T>(x: T[]) => T | undefined = (x) => x[0];
  console.log(f2([4]), f2(["z"])?.length);
}
{
  function id<T>(x: T): T {
    return x;
  }
  const o = {
    f: id,
    g: 1
  };
  console.log(o.f(2), o.f("b"));
  function mk() {
    const f = <T>(x: T) => [x, x];
    return f;
  }
  const f = mk();
  console.log(f(1), f("a"));
}
{
  function id<T>(x: T): T {
    return x;
  }
  class A {
    f = id;
  }
  const a = new A();
  console.log(a.f(1), a.f("s"));
}
{
  function use(f: <T>(x: T) => T) {
    return [f(1), f("a")];
  }
  const g = <T>(x: T) => x;
  console.log(use(g));
  console.log(use((x) => x));
}
{
  class Q {
    n = 3;
    mk() {
      return <T>(x: T) => [x, this.n] as [T, number];
    }
    f = <T>(x: T) => [x, this.n];
  }
  const q = new Q();
  const m = q.mk();
  console.log(m("a"), q.f(true));
  const fact = { go: function rec<T>(x: T, n: number): T[] {
    return n === 0 ? [] : [x, ...rec(x, n - 1)];
  } };
  console.log(fact.go("r", 3), fact.go(1, 2));
  console.log([1, 2].map(<T>(x: T) => [x]));
  function pipe<
    A,
    B
  >(a: A, f: (a: A) => B): B {
    return f(a);
  }
  console.log(pipe(3, <T>(x: T) => [x]));
  const wrap = {
    of<T>(x: T) {
      return { v: x };
    },
    async later<T>(x: T): Promise<T> {
      return x;
    },
    *gen<T>(x: T): Generator<T> {
      yield x;
      yield x;
    }
  };
  console.log(wrap.of(1).v + 1, wrap.of("s").v.length, [...wrap.gen(4)]);
  wrap.later("w").then((x) => console.log(x.length));
}
{
  const h = <T>(x: T) => ({ v: x });
  const held = { h };
  console.log(held.h<number>(4).v.toFixed(1));
}
{
  let sw: ((x: string) => string) | null = null;
  sw = <T>(x: T) => x;
  console.log(sw("sw"));
}
{
  console.log(typeof (<T>(x: T) => x));
  const f = <T>(x: T) => x;
  console.log(typeof f, typeof function<T>(x: T) {
    return x;
  });
}
{
  type Id = <T>(x: T) => T;
  function id<T>(x: T): T {
    return x;
  }
  function first<T>(xs: T[]): T | undefined {
    return xs[0];
  }
  const a: Id = (x) => x;
  const b: Id = id;
  const c: Id = <T>(x: T) => x;
  const d: Id = function(x) {
    return x;
  };
  for (const f of [
    a,
    b,
    c,
    d
  ]) console.log(f("abc").length, f(4) + 1, f([1, 2])[1], typeof f);
  const f1: <T>(xs: T[]) => T | undefined = first;
  const f2: <T>(xs: T[]) => T | undefined = (xs) => xs[0];
  console.log(f1([4]), f1(["z"])?.length, f2([4]), f2(["zz"])?.length, f2([]));
  function twice(f: <T>(v: T) => T) {
    return f("s").length + f(2);
  }
  console.log(twice(id), twice((v) => v), twice(a));
  function apply<
    A,
    B
  >(f: <T>(v: T, a: A) => [T, A], x: B, a: A) {
    return f(x, a);
  }
  console.log(apply((v, a) => [v, a], 1, "q"));
  interface Codec {
    enc: <T>(v: T) => string;
    dec: <T>(s: string, d: T) => T;
    opt?: <T>(v: T) => T;
  }
  const k: Codec = {
    enc: (v) => JSON.stringify(v),
    dec: (s, d) => typeof d === "number" ? JSON.parse(s) : d
  };
  console.log(k.enc([1]), k.dec("5", 1) + 1, k.dec("5", "d"), k.opt?.(3), k.opt === undefined);
  const n: (x: number) => number = a;
  console.log([1, 2].map(a), n(3), ["q"].map(b));
  class Reg {
    fns: Id[] = [];
    map: <
      T,
      U
    >(xs: T[], f: (x: T) => U) => U[] = (xs, f) => xs.map(f);
    add(f: Id) {
      this.fns.push(f);
      return this;
    }
    run<V>(v: V) {
      return this.fns.reduce((x, f) => f(x), v);
    }
  }
  const r = new Reg().add(id).add((x) => x);
  console.log(r.run("z"), r.map([1, 2], (x) => x * 2), r.map(["a"], (s) => s.length));
  interface Call {
    <T>(x: T): T[];
    tag?: string;
  }
  const w: Call = (x) => [x];
  console.log(w(1), w("a")[0].length);
  let maybe: Id | null = null;
  maybe = a;
  console.log(maybe?.(3));
  type Pick2 = <
    T,
    K extends keyof T
  >(o: T, k: K) => T[K];
  const pk: Pick2 = (o, k) => o[k];
  console.log(pk({
    a: 1,
    b: "x"
  }, "a") + 1, pk({
    a: 1,
    b: "x"
  }, "b").length);
  const kf = <T>(x: T) => () => x;
  const mk: <T>(x: T) => () => T = kf;
  console.log(mk(3)() + 1, mk("a")().length);
  const e: <const T>(x: T) => T = (x) => x;
  console.log(e("lit"));
  const ob: {
    f<T>(v: T): T;
  } | null = { f: (v) => v };
  const g = ob.f;
  console.log(ob?.f(3), ob.f("s").length);
  const g2: (n: number) => number = ob.f;
  console.log(g2(1), [1, 2].map(ob.f));
  function mk2<U>(u: U): {
    f<T>(v: T): [T, U];
  } {
    return { f: (v) => [v, u] };
  }
  console.log(mk2(1).f("a"), mk2("b").f(true));
  const ta: Id = (x) => x;
  console.log(ta<string>("ty").length, k.enc<number[]>([1]), ob.f<number>(4) + 1, JSON.parse<number[]>("[4]")[0] + 1);
}
{
  const id: <T>(x: T) => T = (x) => x;
  console.log(id(1), id("a"));
  interface I {
    f<T>(v: T, n?: number): number;
    h<T>(...xs: T[]): T[];
    k<T>(v: T): T;
    d<T>(v: T, by?: string): string;
  }
  let calls = 0;
  const o: I = {
    f: (v, n = 3) => {
      calls += n;
      return n;
    },
    h: <T>(...xs: T[]) => xs,
    k: (v) => v,
    d(v, by = "o") {
      return by + calls;
    }
  };
  console.log(o.f(1), o.f("q", 9), o.h(1), o.h("a", "b"), o.k(2), o.k("s").length, o.d(1), o.k([1, 2]).length);
  const p: I = {
    f<T>(v: T, n?: number) {
      return n ?? 0;
    },
    h<T>(...xs: T[]) {
      return xs.slice(1);
    },
    k: id,
    d: () => "d"
  };
  console.log(p.f("a"), p.h(1, 2), p.k(7), p.d(1));
  class Z {
    constructor(public i: I) {}
  }
  const q = {
    f<T>(v: T, n = 4) {
      return n;
    },
    h<T>(...xs: T[]) {
      return xs;
    },
    k<T>(v: T) {
      return v;
    },
    d<T>(v: T, by?: string) {
      return by ?? "none";
    }
  };
  console.log(new Z(q).i.f("a"), new Z(q).i.d(3), new Z(q).i.k({ a: 1 }).a);
  interface Store {
    get<K extends string>(k: K): K;
    map<
      T,
      U
    >(xs: T[], f: (x: T) => U): U[];
  }
  const s: Store = {
    get: (k) => k,
    map: <
      T,
      U
    >(xs: T[], f: (x: T) => U) => xs.map(f)
  };
  console.log(s.get("a"), s.map([1, 2], (x) => x + "!"));
}
