// Rest parameters and spread arguments.
export {};
type F = (a: string, b: number, ...r: boolean[]) => string;
const f: F = (...args) => args.length + ":" + args.join("|");
const g: F = (a, ...args) => a + args.length;
console.log(f("x", 1), f("x", 1, true, false), g("q", 2, true));
{
  function f(a: number, b: number, c = 3) {
    return a + b + c;
  }
  const t: [number, number] = [1, 2];
  console.log(f(...t));
  const xs = [
    1,
    2,
    3
  ] as const;
  console.log(f(...xs));
  console.log(Math.max(...[
    1,
    5,
    2
  ], 3));
  class P {
    constructor(public a: number, public b: number) {}
  }
  console.log(new P(...t));
}
{
  const s = { ..."ab" };
  console.log(s);
  const a = { ...[1, 2] };
  console.log(a);
  const n: {
    a: number;
  } | undefined = undefined;
  console.log({ ...n as any });
  const f = {
    ...null,
    ...undefined,
    ...1 as any
  };
  console.log(f);
  console.log({ ...new Map([[1, 2]]) }, { ...new Date(0) });
}
{
  type T = [number, ...string[], boolean];
  const t: T = [
    1,
    "x",
    "y",
    true
  ];
  console.log(t);
}
{
  type T = [a: number, b?: string, ...rest: boolean[]];
  const t: T = [
    1,
    "x",
    true,
    false
  ];
  console.log(t);
  type U = [...T, number];
  function f(...a: T) {
    return a.length;
  }
  console.log(f(1), f(1, "a", true));
}
{
  function f(x = 1, y: string = "d") {
    return x + y;
  }
  const u: number | undefined = Math.random() > 2 ? 5 : undefined;
  const s = Math.random() < 2 ? "s" : undefined;
  console.log(f(u), f(u, s));
  class A {
    constructor(public a = 3) {}
  }
  class B extends A {
    constructor(x?: number) {
      super(x);
    }
  }
  console.log(new B().a, new B(4).a, new A(u).a);
  class R {
    n: number;
    constructor(tag: string, ...xs: number[]) {
      this.n = xs.length;
    }
  }
  class S2 extends R {
    constructor(...ys: number[]) {
      super("t", ...ys);
    }
  }
  class S3 extends R {
    constructor() {
      super("t", 1, 2);
    }
  }
  console.log(new S2(1, 2, 3).n, new S3().n);
}
