// super(...) with undefined for defaults, rest parameters and spreads.
function f(x = 1, y: string = "d") { return x + y; } const u: number | undefined = Math.random() > 2 ? 5 : undefined; const s = Math.random() < 2 ? "s" : undefined;
console.log(f(u), f(u, s)); class A { constructor(public a = 3) {} } class B extends A { constructor(x?: number) { super(x); } } console.log(new B().a, new B(4).a, new A(u).a);
class R { n: number; constructor(tag: string, ...xs: number[]) { this.n = xs.length; } } class S2 extends R { constructor(...ys: number[]) { super("t", ...ys); } } class S3 extends R { constructor() { super("t", 1, 2); } } console.log(new S2(1, 2, 3).n, new S3().n);
