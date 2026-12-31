// `typeof x` of a variable around a local class or generic function.
export {};
function a(n: number) {
  let made = 0;
  class L {
    v: typeof made = 1;
    m(x: typeof n): typeof made {
      return x + made + this.v;
    }
  }
  return new L().m(3);
}
console.log(a(4));
function b() {
  const o = {
    a: 1,
    b: "x"
  };
  class L {
    v: typeof o = {
      a: 2,
      b: "y"
    };
    m(k: keyof typeof o) {
      return this.v[k];
    }
    w: typeof o.b = "z";
  }
  return new L().m("b") + new L().w;
}
console.log(b());
function c() {
  const o = {
    a: 1,
    b: "x"
  };
  class L {
    static v: typeof o = {
      a: 2,
      b: "y"
    };
    static m(k: keyof typeof o) {
      return L.v[k];
    }
  }
  return L.m("b");
}
console.log(c());
function d<T>(x: T) {
  const xs = [x];
  class L {
    all: typeof xs = [];
    add(v: (typeof xs)[number]) {
      this.all.push(v);
      return this;
    }
  }
  class M extends L {
    first(): typeof x {
      return this.all[0];
    }
  }
  return new M().add(x) as M;
}
const m1 = d(5), m2 = d("q");
console.log(m1.first(), m2.first(), m1.all, m2.all);
function e(k: number): number {
  const w = { k };
  function g<U>(u: U, v: typeof w): [U, typeof w] {
    return [u, v];
  }
  const r = g("s", { k: 9 });
  return r[1].k + w.k;
}
console.log(e(1));
function f() {
  const seen = new Map<string, number>();
  type S = typeof seen;
  interface I {
    s: typeof seen;
  }
  class P implements I {
    s: S = new Map();
    t: I = { s: seen };
  }
  seen.set("a", 1);
  return new P().t.s.size;
}
console.log(f());
function h<T>(x: T, deep: number): string {
  const y = [x];
  class L {
    v: typeof y = [x];
  }
  if (deep) h(String(deep), 0);
  return JSON.stringify(new L().v);
}
console.log(h(1, 1), h(true, 2));
