// More types of the members of classes.
export {};
class A {
  static n = 0;
  static list: string[] = [];
  static mode: "x" | "y" = "x";
  private static p = 1;
  protected static q = "q";
  static cfg = { a: 1 };
  static bump(by: number) {
    this.n += by;
    this.p++;
    return [this.n, this.p];
  }
  static add(s: string) {
    this.list = [...this.list, s];
    return this.list.length;
  }
  static push(s: string) {
    this.list.push(s);
  }
  static setQ(q: string) {
    this.q = q;
    return this.q;
  }
}
class B extends A {
  static get2() {
    return this.n;
  }
  static {
    this.n = 40;
  }
}
class C extends B {
  static set2() {
    super.n = 7;
    return [super.n, this.n];
  }
}
console.log(A.n, B.n, C.n);
console.log(B.bump(2), A.bump(1), C.bump(1), A.n, B.n, C.n);
console.log(C.set2(), A.n, B.n, C.n);
B.add("b");
C.add("c");
A.add("a");
console.log(A.list, B.list, C.list);
A.push("z");
C.push("cc");
console.log(A.list, B.list, C.list);
B.mode = "y";
console.log(A.mode, B.mode, C.mode);
console.log(C.setQ("w"), B.setQ("v"), A.setQ("u"));
B.cfg.a = 5;
console.log(A.cfg, C.cfg);
[B.n, C.n] = [1, 2];
B.n++;
console.log(A.n, B.n, C.n, B.get2(), C.get2());
const k: typeof A = C;
k.n = 77;
console.log(A.n, B.n, C.n);
class D<T> {
  static made = 0;
  constructor(public t: T) {
    D.made++;
  }
  static reset() {
    this.made = 0;
  }
}
class E extends D<string> {}
new E("s");
new D(1);
E.reset();
console.log(D.made, E.made);
E.made = 4;
console.log(D.made, E.made);
namespace N {
  export class F {
    static v = 1;
  }
  export class G extends F {
    static w() {
      this.v = 3;
    }
  }
}
N.G.w();
console.log(N.F.v, N.G.v);
