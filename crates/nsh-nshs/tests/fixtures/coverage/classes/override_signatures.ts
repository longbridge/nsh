// Methods overridden with other parameter and return types, written or
// inferred: calls through the base class convert.

class A1 { m(x: number) { return x > 0 ? x : null; } }
class B1 extends A1 { m(x: number) { return x + 1; } }
const as1: A1[] = [new A1(), new B1()];
for (const a of as1) console.log(a.m(5), a.m(-5));

class A2 { m(x: number): number | null { return null; } }
class B2 extends A2 { m(x: number) { return x + 1; } }
const as2: A2[] = [new A2(), new B2()];
for (const a of as2) console.log(a.m(5));
console.log(new B2().m(3) + 1);

class A3 { m(x: number) { return x > 0 ? x : null; } }
class B3 extends A3 { m(x: number): number { return x + 1; } }
const as3: A3[] = [new A3(), new B3()];
for (const a of as3) console.log(a.m(5), a.m(-5));

class A4 { get v(): number | null { return null; } h?: (x: number) => number; }
class B4 extends A4 { get v(): number { return 4; } }
const as4: A4[] = [new A4(), new B4()];
for (const a of as4) console.log(a.v);

class A5 { m() { throw new Error("abstract"); } run() { this.m(); console.log("after"); } }
class B5 extends A5 { m() { console.log("B.m"); } }
new B5().run();
try { new A5().run(); } catch (e) { console.log((e as Error).message); }

abstract class A6 { abstract m(x: number): void; go() { this.m(3); } }
class B6 extends A6 { m(x: number) { return x * 2; } }
class C6 extends B6 { m(x: number) { console.log("C", x); return 1; } }
new B6().go(); new C6().go(); const b6: B6 = new C6(); console.log(b6.m(4));

type S7 = number | string;
class A7 { m(x: number) { return x > 0 ? [x] : undefined; } get g(): S7 { return 1; } }
class B7 extends A7 { m(x: number) { return [x, x]; } get g() { return "b"; } }
class C7 extends B7 { m(x: number) { return super.m(x).concat([7]); } get g() { return "c"; } }
const as7: A7[] = [new A7(), new B7(), new C7()];
for (const a of as7) console.log(a.m(-1)?.length, a.m(2)?.length, a.g);
const c7: B7 = new C7(); console.log(c7.m(1).length, c7.g.length);

class A8 { g<T>(x: T): T | null { return null; } }
class B8 extends A8 { g<T>(x: T): T { return x; } }
const as8: A8[] = [new A8(), new B8()];
for (const a of as8) console.log(a.g(5), a.g("s"));
console.log(new B8().g(7) + 1);

class A9 { m(x: number, y: number = 1): string { return "A" + x + y; } }
class B9 extends A9 { m(x: number | string, y: number = 2): string { return "B" + x + y; } }
const as9: A9[] = [new A9(), new B9()];
for (const a of as9) console.log(a.m(5), a.m(5, 6));

class A10 { m(x: number, y: number = 1): number | null { return x + y; } }
class B10 extends A10 { m(x: number, y: number = 2): number { return x * y; } }
const as10: A10[] = [new A10(), new B10()];
for (const a of as10) console.log(a.m(5), a.m(5, 6));

class A11 { m(x: number): string { return "A" + x; } n(a: string, b: string): string { return a + b; } }
class B11 extends A11 { m(x: number, ...r: string[]): string { return "B" + x + r.length; } n(...p: string[]): string { return "B" + p.join("-"); } }
for (const a of [new A11(), new B11()]) console.log(a.m(1), a.n("p", "q"));

interface Shape12 { area(): number; label(p?: string): string; }
abstract class Base12 implements Shape12 { abstract area(): number; label(p?: string) { return (p ?? "-") + this.area(); } scale(k = 2) { return this.area() * k; } }
class Sq12 extends Base12 { constructor(private s: number) { super(); } area() { return this.s ** 2; } scale(k = 3) { return super.scale(k) + 0.5; } }
class Ci12 extends Base12 { area() { return 3; } label(p?: string) { return "ci" + super.label(p); } }
const bs12: Base12[] = [new Sq12(2), new Ci12()];
for (const b of bs12) console.log(b.area(), b.label(), b.label("p"), b.scale(), b.scale(1), b.scale(undefined));
const ss12: Shape12[] = bs12; for (const s of ss12) console.log(s.label(), s.area());
const f12 = bs12[0].scale; const g12 = (b: Base12) => b.scale(); console.log(bs12.map(g12), bs12.map((b) => b.label("z")));
