// Fields, accessors and computed members.
export {};
class A {
  x = 1;
}
class B extends A {
  declare x: number;
}
console.log(new B().x);
const o = {
  _v: 1,
  get v() {
    return this._v;
  },
  set v(x) {
    this._v = x;
  },
  ["m" + 1](a: number) {
    return a;
  },
  async am() {
    return 1;
  },
  *gm() {
    yield 1;
  },
  async *agm() {
    yield 2;
  }
};
o.v = 5;
console.log(o.v, o.m1(2), [...o.gm()]);
o.am().then(console.log);
{
  abstract class A {
    abstract get v(): number;
    abstract set v(x: number);
  }
  class B extends A {
    #v = 1;
    get v() {
      return this.#v;
    }
    set v(x) {
      this.#v = x;
    }
  }
  const b: A = new B();
  b.v = 4;
  console.log(b.v);
}
{
  class A {
    constructor(private readonly x: number, protected y?: string, public z = 3) {}
    s() {
      return [
        this.x,
        this.y,
        this.z
      ];
    }
  }
  console.log(new A(1).s());
}
{
  const k = "foo";
  class A {
    [k]() {
      return 1;
    }
    ["b" + "c"] = 2;
    static [`d`] = 3;
    [Symbol.toStringTag] = "T";
  }
  const a = new A();
  console.log(a.foo(), a.bc, A.d, String(a));
}
{
  class A {
    f = <T>(x: T): T[] => [x];
  }
  const a = new A();
  console.log(a.f(1), a.f("s"));
}
{
  interface B {
    self(): this;
  }
  type C = {
    me(): C;
  };
  class A {
    a = 1;
    self(): this {
      return this;
    }
    eq(o: this) {
      return o === this;
    }
  }
  const a = new A();
  console.log(a.self().a, a.eq(a));
}
{
  const o = {
    _v: 1,
    get v() {
      return this._v;
    },
    set v(x) {
      this._v = x;
    }
  };
  o.v = 5;
  console.log(o.v);
}
{
  const o = {
    _v: 1,
    get v() {
      return this._v;
    },
    set v(x) {
      this._v = x;
    },
    *gm() {
      yield 1;
    }
  };
  o.v = 5;
  console.log(o.v, [...o.gm()]);
}
{
  const o = {
    _v: 1,
    get v() {
      return this._v;
    },
    ["m" + 1](a: number) {
      return a;
    }
  };
  console.log(o.m1(3));
}
