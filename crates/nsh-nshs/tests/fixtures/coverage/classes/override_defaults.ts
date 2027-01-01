// Overriding methods fill in the arguments a call through the base class
// leaves out, or passes as `undefined`, with their own default values.

class A1 { m(x: number, y: number = 1, z: number = 2): string { return "A" + x + y + z; } }
class B1 extends A1 { m(x: number): string { return "B" + x; } }
const as1: A1[] = [new A1(), new B1()];
for (const a of as1) console.log(a.m(5), a.m(5, 6), a.m(5, 6, 7));

class A2 { m(x: number, y: number = 1): string { return "A" + x + y; } }
class B2 extends A2 { m(x: number, y?: number): string { return "B" + x + y; } }
class C2 extends A2 { m(x: number, y: number = 3, z: string = "z"): string { return "C" + x + y + z; } }
const as2: A2[] = [new A2(), new B2(), new C2()];
for (const a of as2) console.log(a.m(5), a.m(5, 6), a.m(5, undefined));

abstract class A3 { abstract m(x: number, y?: number): string; }
class B3 extends A3 { m(x: number, y: number = 2): string { return "B" + x * y; } }
class C3 extends A3 { m(x: number, y: number = 3): string { return "C" + x * y; } }
const as3: A3[] = [new B3(), new C3()];
for (const a of as3) console.log(a.m(5), a.m(5, 6), a.m(5, undefined));

abstract class A4 { m(x: number, y: number = 1): string { return "A" + x + y; } abstract k(x: number, y?: number): string; }
class B4 extends A4 { m(x: number, y: number = 2): string { return "B" + x + y; } k(x: number, y = 9) { return "k" + x + y; } }
const a4: A4 = new B4();
console.log(a4.m(5), a4.m(5, 6), a4.k(1), a4.k(1, 2), a4.k(1, undefined));
class C4 extends B4 { m(x: number, y: number = 3): string { return super.m(x) + "C" + x + y; } }
const c4: A4 = new C4();
console.log(c4.m(5), c4.k(1));

class N5 { constructor(public v: number) {} eq(o: N5, eps = 0.5) { return Math.abs(this.v - o.v) < eps; } clone(d = 0) { return new N5(this.v + d); } get kind(): string | null { return this.v > 1 ? "big" : null; } }
class M5 extends N5 { constructor(v: number, public w: string) { super(v); } eq(o: N5, eps = 2) { return super.eq(o, eps); } clone(d = 1) { return new M5(this.v + d, this.w + "!"); } get kind() { return this.w; } }
class K5 extends M5 { clone(d = 5) { return new K5(this.v + d, "k"); } get kind() { return "K" + this.v; } }
const xs5: N5[] = [new N5(1), new M5(2, "m"), new K5(3, "x")];
for (const x of xs5) console.log(x.eq(new N5(2.5)), x.clone().v, x.clone(10).v, x.kind);
const ms5: M5[] = [new M5(1, "a"), new K5(1, "b")];
for (const m of ms5) console.log(m.clone().w.length, m.clone().clone().v, m.kind.length);

class A6 { m<T>(x: T, y: number = 1): string { return "A" + x + y; } }
class B6 extends A6 { m<T>(x: T, y: number = 2): string { return "B" + x + y; } }
const as6: A6[] = [new A6(), new B6()];
for (const a of as6) console.log(a.m(5), a.m("s", 7));

class A7 {
  m(y: number = 1): string { return "A" + y; }
  s(y: string = "a"): string { return "A" + y.toUpperCase(); }
  two(x: number, y: string = "a" + x): string { return "A" + x + y; }
  g<T>(x: T, y: string = "a"): string { return "A" + x + y.toUpperCase(); }
}
class B7 extends A7 {
  m(y: number = 2): string { return "B" + y; }
  s(y: string = "b"): string { return "B" + y.toUpperCase(); }
  two(x: number, y: string = "b" + x): string { return "B" + x + y; }
  g<T>(x: T, y: string = "b"): string { return "B" + x + y.toUpperCase(); }
}
const as7: A7[] = [new A7(), new B7()];
const ns7: (number | undefined)[] = [undefined, 9];
const ss7: (string | undefined)[] = [undefined, "z"];
for (const a of as7) {
  for (const n of ns7) console.log(a.m(n));
  for (const s of ss7) { console.log(a.s(s), a.two(1, s), a.g(true, s)); }
}

class A8 { g<T>(x: T): string { return "A" + x; } }
class B8 extends A8 { g<T>(x: T, y: number = 3): string { return "B" + x + y; } }
class C8 extends B8 { g<T>(x: T, y: number = 4): string { return "C" + x + y; } }
const as8: A8[] = [new A8(), new B8(), new C8()];
for (const a of as8) console.log(a.g(5), a.g("s"));
const bs8: B8[] = [new B8(), new C8()];
for (const b of bs8) console.log(b.g(5), b.g(5, 6), b.g(5, undefined));

class A9 { m(x: number, y: number = 1, ...r: string[]): string { return "A" + x + y + r.join(); } }
class B9 extends A9 { m(x: number, y: number = 2, ...r: string[]): string { return "B" + x + y + r.join(); } }
const as9: A9[] = [new A9(), new B9()];
for (const a of as9) console.log(a.m(5), a.m(5, 6), a.m(5, 6, "p", "q"), a.m(5, undefined, "p"));

class A10 { g<T>(x: T, y = 1): T | null { return y > 1 ? x : null; } }
class B10<U> extends A10 { constructor(public u: U) { super(); } g<T>(x: T, y = 5): T { return x; } }
class C10 extends B10<string> { g<T>(x: T, y = 0): T { return super.g(x, y); } h<K, V>(k: K, v?: V, n = 3): string { return k + "/" + v + "/" + n; } }
const as10: A10[] = [new A10(), new B10(1), new C10("c")];
for (const a of as10) console.log(a.g(5), a.g("s", 2), a.g(true, undefined));
const c10 = new C10("q"); console.log(c10.g(7).toFixed(1), c10.h(1), c10.h("a", 2), c10.h("a", undefined, undefined));

class A11 { constructor(public n: number = 1) {} m(x: number, ...r: number[]): string { return "A" + x + r.length; } }
class B11 extends A11 { m(x: number, ...r: number[]): string { return "B" + super.m(x, ...r); } }
class D11 extends B11 { m(x: number): string { return "D" + super.m(x, 1, 2); } }
const as11: A11[] = [new A11(), new B11(), new D11(undefined)];
for (const a of as11) console.log(a.m(5), a.m(5, 6, 7), a.n);
