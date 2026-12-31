// Functions of any signature as `(...args: any[]) => any`, isPrototypeOf, and instances of Object.
const F: Function = Math.max; console.log(F(1, 2));
const s = (...xs: string[]) => xs.join("-"); const g: Function = s; console.log(g("a", "b"));
type Any = (...args: any[]) => any; const h: Any = s; console.log(h("q", "r", "s"));
const mixed = (n: number, ...r: string[]) => n + r.join(); const m: Any = mixed; console.log(m(1, "x", "y"));
function wrap(fn: (...args: any[]) => any) { return (...args: any[]) => fn(...args); } console.log(wrap(s)("w", "z"), wrap(mixed)(3, "t"));
class A { f(...n: number[]) { return n.length; } } const a = new A(); const af: Any = a.f; console.log(typeof af);
console.log(A.prototype.isPrototypeOf(a), Object.prototype.isPrototypeOf(a));
class B extends A {} console.log(A.prototype.isPrototypeOf(new B()), B.prototype.isPrototypeOf(a), Array.prototype.isPrototypeOf([]), Object.prototype.isPrototypeOf(3 as any));
console.log([1] instanceof Object, (() => 1) instanceof Object, ("s" as any) instanceof Object, (null as any) instanceof Object, new Map() instanceof Object);
