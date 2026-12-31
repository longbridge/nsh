// Interfaces of the names of classes, and `declare` fields.
export {};
class A {
  a = 1;
}
interface A {
  x?: number;
}
const a = new A();
console.log(a, "x" in a);
a.x = 3;
console.log(a.x, a.a, a, "x" in a);
interface R {
  req: number;
  m(): void;
}
class R {
  a = 1;
}
const r = new R();
console.log(r);
r.req = 3;
console.log(r, { ...r }, JSON.stringify(r));
try {
  r.m();
} catch (e) {
  console.log((e as Error).name);
}
interface Base {
  b?: string;
}
interface B<T> extends Base {
  v?: T;
}
class B<T> {
  constructor(public w: T) {}
}
const b = new B(1);
b.v = b.w;
b.b = "q";
console.log(b, Object.keys(b));
class D extends B<string> {
  k = 1;
}
console.log(new D("x"));
namespace N {
  export class C {
    a = 1;
  }
  export interface C {
    z?: number;
  }
}
const c = new N.C();
c.z = 1;
console.log(c);
class E {
  declare x?: number;
  a = 1;
}
const e = new E();
console.log(e, "x" in e, Object.keys(e));
for (const k in e) console.log(k);
e.x = 1;
console.log(e, "x" in e);
class F extends E {
  declare a: number;
  q = 3;
}
console.log(new F(), Object.keys(new F()));
class K {
  declare z: string;
  constructor() {
    this.z = "z";
  }
  y = 2;
}
console.log(new K(), JSON.stringify(new K()));
