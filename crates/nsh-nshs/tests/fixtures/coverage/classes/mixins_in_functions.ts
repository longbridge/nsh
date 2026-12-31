// Mixins called inside functions.
export {};
type Ctor<T = {}> = new (...args: any[]) => T;
function Mod(n: string, k = 2) {
  return class {
    at = n;
    k = k;
    static of = n;
    hi() {
      return this.at + k;
    }
  };
}
function q(k: number) {
  const tag = "local" + k;
  const T = <B extends Ctor>(Base: B) => class extends Base {
    at = k;
    up() {
      return this.at * 2;
    }
  };
  class P {
    p = 1;
    constructor(public z = 9) {}
  }
  class Q extends T(P) {
    y = 2;
  }
  const x = new Q(4);
  console.log(x.at, x.p, x.z, x.y, x.up(), x instanceof P);
  function W(n: string, m?: number) {
    let made = 0;
    class In {
      n = n;
      m = m;
      static get made() {
        return made;
      }
      constructor() {
        made++;
      }
    }
    return In;
  }
  class A extends W("a") {
    a = 1;
  }
  class B extends W("b", k) {}
  new A();
  new A();
  new B();
  console.log(new A().n, new B().m, A.made, B.made, new A().m);
  class M extends Mod(tag) {
    z = 3;
  }
  class M2 extends Mod("lit", k * 3) {}
  class M3 extends Mod(tag, undefined) {}
  console.log(new M().hi(), M.of, new M2().hi(), new M3().k, new M().z);
  class D extends T(T(W("deep"))) {}
  console.log(new D().n, new D().up());
  return new class extends W("expr", 3) {
    more = k;
  }();
}
const r = q(5);
console.log(r.n, r.m, r.more);
console.log(q(6).more);
{
  function T() {
    return class {
      static made = 5;
      static make() {
        return this.made + 1;
      }
    };
  }
  class T2 extends T() {
    static made = 9;
  }
  console.log(T2.make());
}
const f = (n: number) => class extends Mod("x" + n) {
  own = n;
};
console.log(new (f(1))().hi(), new (f(2))().own);
