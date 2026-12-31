// Each run of a function has its own static members of its classes.
export {};
function mk(n: number) {
  let made = 0;
  let base = n;
  class L {
    static get made() {
      return made;
    }
    static set made(v: typeof made) {
      made = v;
    }
    static get base(): typeof base {
      return base;
    }
    static set base(v: typeof base) {
      base = v;
    }
    static make() {
      L.made++;
      return new L();
    }
    v = n;
  }
  {
    L.base *= 2;
  }
  return L;
}
const A1 = mk(1), A2 = mk(5);
A1.make();
A1.make();
A2.make();
console.log(A1.made, A2.made, A1.base, A2.base, A2.make().v);
{
  function mk(n: number) {
    class L {
      static twice() {
        return n * 2;
      }
      v = n;
    }
    return L;
  }
  const A = mk(1), B = mk(5);
  console.log(A.twice(), B.twice(), new B().v);
}
{
  function mk(n: number) {
    class L {
      static count = 0;
      constructor() {
        L.count++;
      }
    }
    new L();
    return L;
  }
  const A = mk(1), B = mk(5);
  new A();
  console.log(A.count, B.count);
}
{
  function f(n: number) {
    class L {
      static base = 3;
      static make(k: number) {
        return new L(k);
      }
      constructor(public k: number) {}
      val() {
        return this.k + L.base + n;
      }
    }
    L.base = 4;
    return L.make(2).val();
  }
  console.log(f(1), f(10));
}
{
  function f() {
    class Base {
      static count = 0;
      static tag = "base";
      static inc() {
        this.count += 1;
        return this.count;
      }
      static who() {
        return this.tag;
      }
      static make() {
        return new this();
      }
      hi() {
        return "b";
      }
    }
    class Sub extends Base {
      static tag = "sub";
      hi() {
        return "s";
      }
    }
    Sub.inc();
    console.log(Base.count, Sub.count, Sub.who(), Base.who(), Sub.make().hi(), Base.make().hi());
    Sub.count = 9;
    console.log(Base.count, Sub.count);
  }
  f();
  function g(k: number) {
    class A {
      static n = k;
      static readonly ro = "r";
      static x: number | undefined;
      static #p = 1;
      static get p() {
        return A.#p + k;
      }
      static set p(v) {
        this.#q(v);
      }
      static #q(v: number) {
        A.#p = v;
      }
      static desc(): string {
        return `${this.name}:${this.n}:${this.ro}`;
      }
      static arrows() {
        return [1, 2].map((i) => i + this.n);
      }
    }
    class B extends A {
      static desc() {
        return "B<" + super.desc() + ">";
      }
    }
    class C extends B {
      static n = 100;
      static desc() {
        return "C<" + super.desc() + ">";
      }
      static get p() {
        return super.p * 10;
      }
    }
    class D extends C {}
    A.n++;
    B.n += 5;
    A.n++;
    console.log(A.desc(), B.desc(), C.desc(), D.desc());
    D.n = 7;
    C.n = 8;
    D.x = 3;
    console.log(D.desc(), C.desc(), A.x, C.x, D.x, A.p, C.p, D.p, B.ro, D.arrows());
    A.p = 10;
    console.log(A.p, B.p, D.p);
    const v: typeof A = C;
    v.n = 55;
    console.log(v.n, C.n, D.n, A.n, v.desc());
  }
  g(1);
  g(2);
}
{
  class A {
    #v = 1;
    get p() {
      return this.#v;
    }
    set p(v) {
      this.#v = v * 2;
    }
    static #s = "a";
    static get s() {
      return A.#s;
    }
    static set s(v) {
      A.#s = v + "!";
    }
    get q(): number {
      return 1;
    }
    set q(v) {
      this.#v = v;
    }
  }
  class G<T> {
    constructor(private t: T) {}
    get t2() {
      return this.t;
    }
    set t2(v) {
      this.t = v;
    }
  }
  const a = new A();
  a.p = 5;
  A.s = "x";
  console.log(a.p, A.s);
  a.q = 9;
  console.log(a.p);
  const g = new G("k");
  g.t2 = "z";
  console.log(g.t2);
}
{
  function f(k: number) {
    class A {
      static c = k;
      static d = [k];
      v = k;
      static inc() {
        return ++A.c;
      }
    }
    return A;
  }
  const a = f(1), b = f(10);
  a.inc();
  console.log(a.c, b.c, a.d, b.d, new a().v, new b().v, a === b);
}
{
  function counter() {
    const C = class {
      static n = 0;
      static next() {
        return ++this.n;
      }
    };
    return C;
  }
  const x = counter(), y = counter();
  console.log(x.next(), x.next(), y.next(), x.n, y.n);
  function named() {
    return class Foo {
      static v = 7;
      static w() {
        return Foo.v;
      }
      g() {
        return Foo.v * 2;
      }
    };
  }
  const F = named();
  F.v = 9;
  console.log(F.w(), new F().g(), F.name);
  for (const i of [
    1,
    2,
    3
  ]) {
    class L {
      static v = i * 10;
      static fs = [() => L.v, () => i];
    }
    L.v++;
    console.log(L.v, L.fs.map((f) => f()).join());
  }
  function gen<T>(v: T) {
    class Box {
      static last: T = v;
      static set(t: T) {
        Box.last = t;
      }
      get() {
        return Box.last;
      }
    }
    return {
      get: () => new Box().get(),
      set: (t: T) => Box.set(t)
    };
  }
  const g1 = gen("s"), g2 = gen(3);
  g1.set("t");
  g2.set(4);
  console.log(g1.get(), g2.get());
  function rec(n: number): number {
    class R {
      static d = n;
      static down(): number {
        return R.d === 0 ? 0 : R.d + rec(R.d - 1);
      }
    }
    return R.down();
  }
  console.log(rec(4));
  if (true) {
    class M {
      static readonly list: string[] = [];
      static add(s: string) {
        M.list.push(s);
        return M;
      }
    }
    M.add("a").add("b");
    console.log(M.list);
  }
  class Outer {
    k = 3;
    m() {
      const k = this.k;
      class In {
        static q = k;
        static t() {
          return In.q + k;
        }
      }
      In.q++;
      return In.t();
    }
  }
  console.log(new Outer().m(), new Outer().m());
  function inst() {
    class A {
      static z = 1;
      static is(o: object) {
        return o instanceof A;
      }
    }
    return [A.is(new A()), A.is({})];
  }
  console.log(inst());
  async function as() {
    class T {
      static async go(n: number) {
        await null;
        return n + T.p;
      }
      static p = 2;
      static *it() {
        yield T.p;
        yield 5;
      }
    }
    return [await T.go(1), ...T.it()];
  }
  as().then((r) => console.log(r));
}
{
  function mk(n: number) {
    class L {
      static made = 0;
      static base = n;
      static make() {
        L.made++;
        return new L();
      }
      v = n;
      static {
        L.base *= 2;
      }
    }
    return L;
  }
  const A1 = mk(1), A2 = mk(5);
  A1.make();
  A1.make();
  A2.make();
  console.log(A1.made, A2.made, A1.base, A2.base, A2.make().v);
}
{
  function T() {
    return class {
      static made = 5;
      static {
        this.made++;
      }
      static make() {
        return this.made + 1;
      }
      static get g() {
        return this.made * 2;
      }
      t = 1;
      more() {
        return T2.made;
      }
    };
  }
  class T2 extends T() {
    static own = T2.made + 1;
  }
  console.log(new T2(), T2.made, T2.make(), T2.g, T2.own, new T2().more());
  type C = new (...a: any[]) => object;
  const X = <B extends C>(b: B) => class extends b {
    static made = 5;
    static up() {
      return ++this.made;
    }
    t = 1;
  };
  class P {}
  class U extends X(P) {}
  console.log(new U(), U.made, U.up(), U.made);
  class Q1 extends T() {}
  class Q2 extends T() {}
  Q1.made = 1;
  console.log(Q1.made, Q2.made);
}
