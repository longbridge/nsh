// call, apply and bind where no function uses a `this` of its own.
const f = (a: number, b: number) => a * b; function g(this: void, a: string) { return a; }
console.log(f.call(undefined, 2, 3), f.bind(null, 2, 5)(), f.bind(null, 2)(4), g.call(undefined, "x"), f.apply(null, [2, 9]));
class P { n = 4; get() { return this.n; } } const q = new P(); q.n = 9; console.log(P.prototype.get.call(q as any));
const h: (...xs: number[]) => number = (...xs) => xs.length; console.log(h.apply(null, [1, 2, 3]), h.bind(null, 1)(2));
const p = new P(); const m = p.get.bind(p); p.n = 7; console.log(m(), p.get.call(p));
setTimeout(p.get.bind(p), 0); const bs = [f, f].map((x) => x.bind(null, 3)); console.log(bs[1](3));
