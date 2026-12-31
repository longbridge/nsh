// Functions around a local class.
export {};
function q(k: number) {
  function g() {
    return k;
  }
  function ov(a: number): number;
  function ov(a: string): string;
  function ov(a: any): any {
    return a + a;
  }
  function isS(x: unknown): x is string {
    return typeof x === "string";
  }
  function must(x: unknown): asserts x is number {
    if (typeof x !== "number") throw new Error("no");
  }
  let n = 0;
  const inc = (by = 1) => n += by;
  class A {
    x = g();
    y = ov("s").length;
    z = ov(2).toFixed(1);
    m(v: string | number) {
      inc();
      inc(2);
      return isS(v) ? v.length : v + g();
    }
    w(u: unknown) {
      must(u);
      return [1].map((e) => e + u + g() + ov(1));
    }
    static s() {
      return g() + 1;
    }
    async p() {
      return await h();
    }
  }
  async function k1() {
    return await h() + await k2(1);
  }
  async function h() {
    return g();
  }
  async function k2(d: number): Promise<number> {
    return d ? 1 : k1();
  }
  function* g1(): Generator<number> {
    yield 1;
    yield* g2(1);
  }
  function* g2(d: number): Generator<number> {
    yield 2;
    if (!d) yield* g1();
  }
  const a = new A();
  a.p().then((v) => console.log("p", v));
  k1().then((v) => console.log("k1", v));
  return [
    a.x,
    a.y,
    a.z,
    a.m("abc"),
    a.m(3),
    a.w(4),
    A.s(),
    n,
    [...g1()]
  ];
}
console.log(q(5), q(6));
