// Forms of statements and expressions.
export {};
let i = (1, 2);
console.log(void 0, i, typeof void 0);
if (i = 3, i > 2) console.log(i);
console.log(+true, -"3", ~~3.7, !"", 5 ** 2, 7 % -3, 1 / 0);
function f(x: unknown) {
  switch (true) {
    case typeof x === "string": return "s";
    case x instanceof Date: return "d";
    default: return "?";
  }
}
console.log(f("a"), f(new Date()), f(1));
switch (3 as number) {
  case 1:
  case 3: console.log("three");
  case 4:
    console.log("fall");
    break;
  default: console.log("no");
}
const o: any = { a: { f: () => 3 } };
console.log(o?.a?.f?.(), o.b?.c.d.e, o?.["a"]?.["f"]());
const p: {
  x?: {
    y: number[];
  };
} = {};
console.log(p.x?.y[0], p.x?.y.length);
delete o?.a;
console.log(o);
let t: {
  n: number;
} | null = null as any;
t?.n;
console.log(t?.n ?? "no");
{
  let a = 1, b = 2;
  [a, b] = [b, a];
  ({a, b = 5} = { a: 9 } as {
    a: number;
    b?: number;
  });
  console.log(a, b);
  const o: any = {};
  [o.x, o["y"]] = [1, 2];
  console.log(o);
  const { p: { q = 3 } = {}, ...r } = { z: 1 } as {
    p?: {
      q?: number;
    };
    z: number;
  };
  console.log(q, r);
  function f({ a, b }: {
    a: number;
    b: number;
  }, [c, d = 4]: [number, number?]) {
    return a + b + c + d;
  }
  console.log(f({
    a: 1,
    b: 2
  }, [3]));
}
const b = 10n ** 20n;
console.log(b, b / 3n, BigInt(5) + 1n, typeof b, BigInt.asUintN(8, 257n), -b, b > 5);
console.log(b.toString(16), 123n.toLocaleString());
console.log(5 < b, 3n >= 2.5, 2.5 >= 3n, NaN < 1n, 1n < Infinity, BigInt(true), BigInt(4n));
class Q {
  t: string;
  constructor(a: string, ...r: number[]) {
    this.t = a + r.length;
  }
}
const qa: [string, ...number[]] = [
  "z",
  1,
  2
];
console.log(new Q("a", ...[
  1,
  2,
  3
]).t, new Q(...qa).t);
{
  function assert(c: unknown, m?: string): asserts c {
    if (!c) throw new Error(m);
  }
  function isS(x: unknown): x is string {
    return typeof x === "string";
  }
  const v: unknown = "s";
  assert(isS(v));
  console.log(v.length);
  class T {
    isD(): this is D2 {
      return this instanceof D2;
    }
  }
  class D2 extends T {
    q = 1;
  }
  const t: T = new D2();
  if (t.isD()) console.log(t.q);
}
{
  const o = { ["m" + 1](a: number) {
    return a;
  } };
  console.log(o.m1(3));
}
{
  const o = {
    _v: 1,
    ["m" + 1](a: number) {
      return a;
    },
    *gm() {
      yield 1;
    },
    async *agm() {
      yield 2;
    }
  };
  console.log(o.m1(3));
}
{
  const o = {
    _v: 1,
    ["m" + 1](a: number) {
      return a;
    },
    async am() {
      return 1;
    }
  };
  console.log(o.m1(3));
}
declare const window: any;
console.log(typeof Symbol !== "undefined", typeof Symbol === "function", typeof window === "undefined");
if (typeof window !== "undefined") {
  console.log("browser");
}
{
  const o = {
    get x() {
      return 1;
    },
    y: 2
  };
  const { x, ...r } = o;
  console.log(x, r);
  const k = "y" as const;
  const { [k]: z = 5 } = o;
  console.log(z);
  label: for (const i of [1, 2]) for (const j of [1, 2]) {
    if (j === 2) continue label;
    console.log(i, j);
  }
  const d: Record<string, {
    n: number;
    t?: string;
  }> = {
    a: { n: 1 },
    b: {
      n: 2,
      t: "T"
    }
  };
  const kk = "b";
  const { [kk]: { n, t = "none" }, a: { t: ta = "na" } } = d;
  console.log(n, t, ta);
  function pick(key: string) {
    const { [key]: v = { n: -1 }, ...others } = d;
    return [v.n, Object.keys(others).length];
  }
  console.log(pick("a"), pick("zz"));
}
{
  const o = {
    get x() {
      return 1;
    },
    y: 2
  };
  const { x, ...r } = o;
  console.log(x, r);
  const { y, ...s } = o;
  console.log(y, s.x, Object.keys(s));
  const m = {
    a: 1,
    hi() {
      return "hi";
    },
    get g() {
      return 5;
    }
  };
  const { a, ...mr } = m;
  console.log(a, mr.hi(), mr.g);
  type V = {
    n: number;
    t?: string;
  };
  const vs: V[] = [{
    n: 1,
    t: "a"
  }];
  const [p = { n: -1 }, q = { n: -2 }] = vs;
  console.log(p.n, q.n, p.t);
  const [h = "d", i = "e"] = "k:".split(":").filter(Boolean);
  console.log(h, i);
  let c = 0;
  const next = () => [++c, ++c];
  const [n1 = 0, n2 = 0, n3 = 9] = next();
  console.log(n1, n2, n3, c);
}
