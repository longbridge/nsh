// Constants of functions that name members, and `typeof` in functions.
export {};
function q(v: number) {
  function id<T>(x: T): T {
    return x;
  }
  const g: typeof id = id;
  console.log(g(3).toFixed(1), g("s").length);
  const o1: {
    f: typeof id;
  } = { f: id };
  console.log(o1.f([1]).length);
  function use(h: typeof id) {
    return h(1) + h("a").length;
  }
  console.log(use(id));
  const wrap = <T>(x: T) => [x, v] as const;
  const w2: typeof wrap = wrap;
  console.log(w2("k"), w2(1)[1]);
  const k = Symbol("tag");
  const o = {
    [k]: 1,
    a: 2
  };
  console.log(o, (() => o[k])());
  const REG = Symbol.for("app.x"), NAME = "run";
  const N2 = "go";
  enum E {
    A = "x",
    B = 3
  }
  class C {
    [E.A] = 3;
    [k] = v;
    [N2]() {
      return "go" + v;
    }
    get [NAME]() {
      return this[k] + 1;
    }
    static [k] = "s";
  }
  const c = new C();
  console.log(c, c[k], c.x, c.go(), c[N2](), c.run, C[k], k in c, c[NAME]);
  interface I {
    [k]: number;
    [N2](): string;
  }
  const i: I = c;
  console.log(i[k], i.go());
  type T = {
    [k]?: string;
  };
  const t: T = {};
  t[k] = "z";
  console.log(t, t[k]);
  const a = 1;
  const ob = { p: { z: a } };
  class S {
    static s(x: number) {
      return x;
    }
    static n = 3;
    static get g() {
      return "g";
    }
    m(q: string) {
      return q;
    }
  }
  const f: typeof S.s = (x) => x * 2;
  const n: typeof S.n = 4;
  type P = Parameters<typeof S.s>;
  const p: P = [3];
  const d: typeof ob.p = { z: 2 };
  const s: typeof S.g = "gg";
  const m: typeof S.prototype.m = (q) => q + "!";
  console.log(f(1), n, p, d, s, m("m"));
  return REG;
}
console.log(q(5) === q(6));
{
  const j = "in";
  class B {
    [j] = 1;
  }
  console.log(new B().in);
}
