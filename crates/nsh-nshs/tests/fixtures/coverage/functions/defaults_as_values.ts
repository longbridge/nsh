// Functions and methods with default, fewer, more or rest parameters used
// as ones of another signature, as TypeScript allows.
interface Log {
  log(m: string, level?: string): string;
}
class L implements Log {
  log(m: string, level = "info") {
    return level + ":" + m;
  }
}
const l: Log = new L();
console.log(l.log("a"), l.log("b", "warn"));
interface Mk {
  new (a: string, b?: number): L2;
}
class L2 {
  s: string;
  constructor(a: string, b = 7) {
    this.s = a + b;
  }
}
const mk: Mk = L2;
console.log(new mk("x").s, new mk("x", 1).s);
class Few implements Log {
  log(m: string) {
    return m;
  }
}
const fw: Log = new Few();
console.log(fw.log("z", "y"));
function d(a: number, b = 10) {
  return a + b;
}
const fd: (a: number, b?: number) => number = d;
const fd1: (a: number) => number = d;
const fd2: (a: number, b: number) => number = d;
const fd3: (a: number, b: number, c: string) => number = d;
console.log(fd(1), fd(1, 2), fd1(1), fd2(1, 3), fd3(1, 4, "c"));
console.log([1, 2, 3].map((x: number, i = 100) => x + i).join());
console.log([1, 2, 3].map(d).join());
class A {
  m(x: number, ...r: number[]) {
    return "A" + x + r.join("|");
  }
  get g() {
    return "Ag";
  }
  get h() {
    return 1;
  }
}
class B extends A {
  m(x: number, y?: number) {
    return "B" + x + y + super.m(x, 1, 2);
  }
  get g() {
    return "B" + super.g;
  }
  k() {
    return super.g + super.h;
  }
}
const a: A = new B();
console.log(a.m(1), a.m(1, 2), a.m(1, 2, 3), a.g, new B().k());
const o = {
  f(a: string, b = "d") {
    return a + b;
  },
};
const oi: { f(a: string, b?: string): string } = o;
console.log(oi.f("1"), oi.f("1", "2"));
const od: { f: (a: string, b?: string) => string } = o;
console.log(od.f("1"), od.f("1", "2"));
