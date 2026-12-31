// Local classes used by what is declared before them, and what is declared after them.
export {};
function rec(n: number): number {
  class R {
    static d = n;
    static down(): number {
      return R.d === 0 ? 0 : R.d + rec(R.d - 1);
    }
  }
  return R.down();
}
function f1() {
  class A {
    m() {
      return x + y();
    }
  }
  const x = 1;
  const y = () => x * 2;
  return new A().m();
}
function f2() {
  class A {
    m() {
      return B.x + new B().q;
    }
  }
  class B {
    static x = 1;
    q = 2;
  }
  return new A().m();
}
function f3() {
  class A {
    m() {
      return B.x;
    }
  }
  class B extends A {
    static x = 4;
  }
  return new B().m();
}
function f4(n: number) {
  class A {
    m() {
      return B.up() + g();
    }
  }
  let c = n;
  function g(): number {
    return new B().z;
  }
  class B extends A {
    static x = 4;
    static up() {
      return this.x += c++;
    }
    z = c;
  }
  return [
    new B().m(),
    new A().m(),
    B.x,
    c
  ];
}
function f5() {
  class P {
    kids: C[] = [];
    add() {
      this.kids.push(new C(this));
      return this;
    }
  }
  class C {
    static made = 0;
    id = ++C.made;
    constructor(public p: P) {}
  }
  const p = new P().add().add();
  return p.kids.map((k) => k.id + (k.p === p ? "!" : "?"));
}
function f6() {
  const go = () => new L().v;
  class L {
    v = k;
  }
  const k = 7;
  return go();
}
console.log(rec(4), f1(), f2(), f3(), f4(1), f4(2), f5(), f6());
function f7() {
  function r2(n: number): number[] {
    class Q {
      m() {
        return n ? [n, ...r2(n - 1)] : [];
      }
    }
    return new Q().m();
  }
  return r2(3);
}
console.log(f7());
switch (1 as number) {
  case 1:
    class Z {
      m() {
        return Y.k;
      }
    }
    class Y {
      static k = "k";
    }
    console.log(new Z().m());
}
for (let i = 0; i < 2; i++) {
  class A {
    m() {
      return B.x;
    }
  }
  class B {
    static x = i;
  }
  console.log(new A().m());
}
