// What a class can extend.
export {};
const M = {
  A: class {
    x = 1;
    hi() {
      return "hi" + this.x;
    }
  },
  B: class Named {
    q = 2;
  }
} as const;
class B extends M.A {
  y = 2;
}
console.log(new B(), new B().hi(), new B() instanceof M.A);
class P {}
const N = { P };
class Q extends N.P {
  z = 1;
}
console.log(new Q(), new Q() instanceof P);
class T extends M.B {}
console.log(new T());
function base() {
  return class {
    z = 1;
  };
}
class C extends base() {
  w = 2;
}
console.log(new C(), new C().z);
function tagged(tag: string) {
  return class {
    tag = tag;
    static made = 0;
    constructor(public id: number) {}
    show() {
      return this.tag + this.id;
    }
  };
}
class U extends tagged("u") {
  constructor() {
    super(7);
  }
}
class V extends tagged("v") {}
console.log(new U().show(), new V(3).show(), new V(3));
const K = tagged("k");
console.log(new K(1).show());
{
  const M = { A: class {
    x = 1;
  } };
  class B extends M.A {
    y = 2;
  }
  console.log(new B());
}
{
  function base() {
    return class {
      z = 1;
    };
  }
  class C extends base() {}
  console.log(new C().z);
}
{
  class C extends null {
    static x = 1;
  }
  console.log(C.x);
}
interface I<T> {
  v: T;
}
namespace N9 {
  export interface J {
    w: number;
  }
}
class A implements I<number>, N9.J {
  v = 1;
  w = 2;
}
console.log(new A());
{
  const C = class {
    x = 1;
    static y = 2;
  };
  console.log(new C().x, C.y, C.name);
  console.log(new class {
    q = 5;
  }().q);
}
{
  const mk = (n: number) => new class {
    constructor(public v = n) {}
    get d() {
      return this.v * 2;
    }
  }();
  console.log(mk(4).d);
  const list = [class A {
    t = 1;
  }, class B {
    t = 2;
  }];
  console.log(list.map((c) => new c().t));
}
{
  const C = abstract_();
  function abstract_() {
    abstract class A {
      abstract f(): number;
      g() {
        return this.f();
      }
    }
    return class extends A {
      f() {
        return 4;
      }
    };
  }
  console.log(new C().g());
}
