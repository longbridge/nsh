// Static methods a local class inherits, whose `this` it is.
export {};
class A {
  static x = 1;
  static get() {
    return this.x;
  }
}
function f() {
  class B extends A {
    static x = 2;
  }
  return B.get();
}
console.log(f());
function g() {
  class C extends A {}
  C.x = 9;
  return [C.get(), A.x];
}
console.log(g());
{
  class A {
    static x = 1;
    static get() {
      return this.x;
    }
    static make() {
      return new this();
    }
  }
  function f(v: number) {
    class B extends A {
      static x = v;
      static y = v * 2;
    }
    return [
      B.get(),
      B.x,
      B.y,
      A.get()
    ];
  }
  console.log(f(2), f(3));
  function g(v: number) {
    class B {
      static x = v;
      static get() {
        return this.x;
      }
    }
    class C extends B {
      static x = v + 1;
    }
    return [C.get(), B.get()];
  }
  console.log(g(4));
}
{
  class A {
    static x = 1;
    static get() {
      return this.x;
    }
  }
  function f(v: number) {
    class B extends A {
      static x = v;
      static y = v * 2;
    }
    return [
      B.get(),
      B.x,
      B.y,
      A.get()
    ];
  }
  console.log(f(2), f(3));
  function g(v: number) {
    class B {
      static x = v;
      static get() {
        return this.x;
      }
    }
    class C extends B {
      static x = v + 1;
    }
    return [C.get(), B.get()];
  }
  console.log(g(4));
}
{
  class A {
    static make() {
      return new this();
    }
    w = 1;
  }
  function f(v: number) {
    class B extends A {
      z = v;
    }
    return B.make().z;
  }
  console.log(f(3));
  function g(v: number) {
    class B extends A {
      z = v;
      static q = v;
    }
    return B.make().z + B.q;
  }
  console.log(g(3));
}
{
  class M {
    static mk() {
      return new this();
    }
  }
  const f = (n: number) => class extends M {
    n = n;
  };
  console.log(f(1).mk().n);
  function g(n: number) {
    return class extends M {
      n = n;
    };
  }
  console.log(g(2).mk().n);
  function h(n: number) {
    const C = class extends M {
      n = n;
    };
    return C.mk().n;
  }
  console.log(h(3));
  function k(n: number) {
    class C extends M {
      n = n;
    }
    return C;
  }
  console.log(k(3).mk().n);
}
class Model {
  static count = 0;
  id = 0;
  static create(id: number) {
    const m = new this();
    m.id = id;
    this.count++;
    return m;
  }
}
function loc(p: string) {
  class V extends Model {
    tag = p;
  }
  class X extends V {
    more = p + p;
  }
  const v = X.create(2);
  V.create(1);
  return [
    v.more,
    v.tag,
    V.count,
    X.count
  ];
}
console.log(loc("q"), loc("r"));
