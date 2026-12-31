// Functions with properties, and `Function`.
export {};
function test(n: string) {
  console.log("run", n);
}
test.skip = (n: string) => console.log("skip", n);
test.only = 1;
test.skip("a");
test("b");
console.log(test.only);
function f() {
  return f.count;
}
f.count = 3;
console.log(f(), f.count);
const g = Object.assign(() => 1, { extra: 2 });
console.log(g(), g.extra);
type H = {
  (x: number): string;
  tag: string;
};
const h: H = Object.assign((x: number) => String(x), { tag: "t" });
console.log(h(1), h.tag);
{
  const F: Function = Math.max;
  console.log(F(1, 2));
  const s = (...xs: string[]) => xs.join("-");
  const g: Function = s;
  console.log(g("a", "b"));
  type Any = (...args: any[]) => any;
  const h: Any = s;
  console.log(h("q", "r", "s"));
  const mixed = (n: number, ...r: string[]) => n + r.join();
  const m: Any = mixed;
  console.log(m(1, "x", "y"));
  function wrap(fn: (...args: any[]) => any) {
    return (...args: any[]) => fn(...args);
  }
  console.log(wrap(s)("w", "z"), wrap(mixed)(3, "t"));
  class A {
    f(...n: number[]) {
      return n.length;
    }
  }
  const a = new A();
  const af: Any = a.f;
  console.log(typeof af);
  console.log(A.prototype.isPrototypeOf(a), Object.prototype.isPrototypeOf(a));
  class B extends A {}
  console.log(A.prototype.isPrototypeOf(new B()), B.prototype.isPrototypeOf(a), Array.prototype.isPrototypeOf([]), Object.prototype.isPrototypeOf(3 as any));
  console.log([1] instanceof Object, (() => 1) instanceof Object, "s" as any instanceof Object, null as any instanceof Object, new Map() instanceof Object);
}
