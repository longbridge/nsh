// Local classes that use the variables around them.
export {};
class A {
  y = [1, 2].map((n) => n * 2).length;
}
console.log(new A().y);
{
  function f(n: number) {
    class B {
      v = n;
    }
    class A {
      m() {
        return new B().v;
      }
    }
    return new A().m();
  }
  console.log(f(3));
}
{
  function f<T>(t: T) {
    let b: Box | undefined;
    class Box {
      v = t;
      w = [t];
    }
    b = new Box();
    return b.w[0];
  }
  console.log(f(3), f("x"));
}
{
  function f(n: number) {
    let k = n;
    class A {
      v = k;
      up() {
        k++;
        return k;
      }
    }
    const a = new A();
    a.up();
    console.log(a, JSON.stringify(a), Object.keys(a));
    return k;
  }
  console.log(f(3));
}
{
  function f(n: number) {
    class B {
      v = n;
    }
    function g(n: number) {
      return new B().v;
    }
    return g(5);
  }
  console.log(f(3));
}
{
  class A {
    #v = 1;
    ro = "a";
    get p() {
      return this.#v;
    }
    set p(v) {
      this.#v = v;
    }
    get q(): string {
      return "q";
    }
    m(n: number) {
      return n;
    }
  }
  const x: A["p"] = 4;
  const y: A["q"] = "z";
  const z: A["m"] = (n) => n + 1;
  const a = new A();
  a.p = 5;
  console.log(x, y, z(1), a.p);
  class S {
    static get s() {
      return 3;
    }
    static f = "x";
  }
  const t: (typeof S)["s"] = 5;
  const u: (typeof S)["f"] = "y";
  console.log(t, u);
}
{
  function g(): {
    a?: number;
  } | undefined {
    return { a: 4 };
  }
  class A {
    x = g()?.a ?? 3;
    y = [1, 2].map((n) => n * 2).length;
    z = ((k: number) => {
      const q = k * 2;
      return q;
    })(4);
  }
  console.log(new A());
  function h(n: number) {
    class B {
      x = g()?.a ?? n;
    }
    return new B().x;
  }
  console.log(h(2));
}
{
  class A {
    z = ((k: number) => {
      const q = k * 2;
      return q;
    })(4);
  }
  console.log(new A().z);
}
{
  function g(): {
    a?: number;
  } | undefined {
    return { a: 4 };
  }
  class A {
    x = g()?.a ?? 3;
  }
  console.log(new A().x);
}
{
  function f() {
    let o: K | undefined;
    class K {
      own: any = o = this;
      v = 1;
    }
    new K();
    return o!.v;
  }
  console.log(f());
}
{
  function f() {
    let o: K;
    class K {
      v = 1;
      w() {
        return o.v;
      }
    }
    o = new K();
    return o.w();
  }
  console.log(f());
}
{
  function f(n: number) {
    class A {
      constructor(public v = n) {}
    }
    return new A().v;
  }
  console.log(f(3));
}
{
  function f(n: number) {
    class A {
      w = n * 2;
      m(x = n) {
        return x;
      }
    }
    return new A().w + new A().m();
  }
  console.log(f(3));
}
{
  function f(n: number) {
    class A {
      constructor(public v: number = n) {}
    }
    return new A().v;
  }
  console.log(f(3));
  function g(n: number) {
    n++;
    class A {
      constructor(v = n) {
        n += v;
      }
    }
    const a = new A();
    return n;
  }
  console.log(g(3));
  const mk = (n: number) => {
    class A {
      constructor(public v = n, w?: string) {}
    }
    class B extends A {
      k = n;
    }
    const K = A;
    return [
      new K().v,
      new B().v,
      new B().k,
      new A(7).v
    ];
  };
  console.log(mk(4));
  console.log(new class {
    constructor(public v = 3) {}
  }().v);
}
{
  function f(n: number) {
    class B {
      v = n;
      set(k: number) {
        n = k;
      }
      get() {
        return n;
      }
      static make(n: string) {
        return [new B().v, n];
      }
    }
    function g(n: number) {
      const b = new B();
      b.set(b.get() + n);
      return b.v;
    }
    const h = (o: {
      n: string;
    }) => {
      const { n } = o;
      return {
        n,
        v: new B().v
      };
    };
    function k() {
      let n = "a";
      ({n} = { n: "z" });
      const r = [1, 2].map((n) => n + new B().get());
      return [
        n,
        r,
        new B().v
      ];
    }
    try {
      throw new Error("e");
    } catch (n) {
      console.log(n instanceof Error, new B().v);
    }
    console.log(g(5), g(6), n, h({ n: "q" }), k(), B.make("s"));
    {
      const n = () => new B().v;
      console.log(n(), n.name);
    }
    function gen<T>(x: T) {
      return [x, n];
    }
    {
      const n = 100;
      console.log(gen(n), gen("w"));
    }
    for (const n of [7]) console.log(gen(n));
  }
  f(3);
}
