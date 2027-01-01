// Mixins.
export {};
type Ctor<T = {}> = new (...args: any[]) => T;
class Point {
  static made = 0;
  constructor(public x: number, public y = 2, readonly o?: string) {
    Point.made++;
  }
  sum() {
    return this.x + this.y;
  }
}
const Tagged = <B extends Ctor<Point>>(Base: B, tag: string) => class Tagged extends Base {
  tag = tag;
  static kind = "tagged:" + tag;
  label() {
    return this.tag + this.sum();
  }
};
function Timed<B extends Ctor>(Base: B) {
  class Timed extends Base {
    at = 5;
    constructor(...args: any[]) {
      super(...args);
      this.at += args.length;
    }
    age() {
      return this.at;
    }
  }
  return Timed;
}
class Named extends Timed(Tagged(Point, "t")) {
  name = "N";
  hello() {
    return this.name + this.label() + this.age();
  }
}
const n = new Named(1, 5);
console.log(n.hello(), n.x, n instanceof Point, Named.kind, Point.made);
const T2 = Timed(Error);
const e = new T2("boom");
console.log(e.message, e.age(), e instanceof Error);
class Plain {}
class Two extends Timed(Timed(Plain)) {}
console.log(new Two().age());
function local() {
  const K = Tagged(Point, "k");
  return new K(3).label();
}
console.log(local());
const D = Tagged(class extends Point {
  sum() {
    return 100;
  }
}, "d");
console.log(new D(1).label());
{
  type Ctor<T = {}> = new (...args: any[]) => T;
  function Timed<B extends Ctor>(Base: B) {
    return class extends Base {
      at = 5;
      age() {
        return this.at + 1;
      }
    };
  }
  class P {
    constructor(public n: string) {}
    hi() {
      return "hi " + this.n;
    }
  }
  const TP = Timed(P);
  const t = new TP("a");
  console.log(t.hi(), t.age(), t.n, t instanceof P);
}
{
  type Ctor<T = {}> = new (...a: any[]) => T;
  class P {
    p = 1;
    hi() {
      return "hi";
    }
  }
  function T1<B extends Ctor>(Base: B) {
    class X extends Base {
      t = 2;
    }
    return X;
  }
  const T2 = <B extends Ctor>(Base: B) => class extends Base {
    u = 3;
  };
  function T3<B extends Ctor<P>>(Base: B, tag: string) {
    return class extends Base {
      tag = tag;
      hi() {
        return super.hi() + tag;
      }
    };
  }
  function T4<B extends Ctor>(Base: B) {
    const M = class extends Base {
      z = 4;
    };
    return M;
  }
  function T5<B extends Ctor>(Base: B) {
    abstract class Y extends Base {
      abstract q(): number;
      w() {
        return this.q();
      }
    }
    return Y;
  }
  class All extends T1(T2(T3(T4(P), "!"))) {}
  const a = new All();
  console.log(a.p, a.t, a.u, a.tag, a.z, a.hi());
  class Z5 extends T5(P) {
    q() {
      return 7;
    }
  }
  console.log(new Z5().w());
}
