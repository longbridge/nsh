// More `this` parameters.
export {};
function greet(this: {
  name: string;
}, a: string, b = "!", ...more: number[]): string {
  return a + this.name + b + more.length;
}
const o = {
  name: "o",
  greet
};
console.log(o.greet("hi "), o.greet("hi ", "?"), o.greet("x", "y", 1, 2), greet.name, o.greet === greet);
class E1 {
  hs: ((this: E1, n: number) => void)[] = [];
  id = 7;
  on(h: (this: E1, n: number) => void) {
    this.hs.push(h);
  }
  fire(n: number) {
    for (const h of this.hs) h.call(this, n);
  }
}
function handler(this: E1, n: number) {
  console.log("h", this.id + n);
}
const e = new E1();
e.on(handler);
e.fire(3);
const any: any = {
  name: "any",
  greet,
  inner: {
    name: "in",
    greet
  }
};
console.log(any.greet("a"), any.inner.greet("b", "c"));
interface G {
  name: string;
  greet?: (a: string) => string;
}
const g: G = {
  name: "g",
  greet
};
console.log(g.greet?.("q "), g.greet!("w "));
function outer(this: {
  name: string;
}, f: () => string) {
  return this.name + f();
}
const w = {
  name: "w",
  outer
};
console.log(w.outer(() => o.greet("n")));
async function later(this: {
  n: number;
}, k: number) {
  await null;
  return this.n + k;
}
const l = {
  n: 4,
  later
};
console.log(await l.later(5));
function gen<T>(this: {
  v: T;
}, x: T): T[] {
  return [this.v, x];
}
console.log(gen.call({ v: 1 }, 2));
function counts(this: void, x: number) {
  return x;
}
console.log([1, 2].map(counts));
namespace N {
  export function m(this: {
    z: number;
  }) {
    return this.z;
  }
  export const obj = {
    z: 5,
    m
  };
}
console.log(N.obj.m(), {
  z: 6,
  m: N.m
}.m());
{
  class P {
    x = 1;
  }
  {
    const s = { m(this: P) {
      return this.x;
    } };
    console.log(s.m.call(new P()));
  }
  {
    const s = {
      x: 5,
      m(this: {
        x: number;
      }, k: number) {
        return this.x + k;
      }
    };
    console.log(s.m.call(new P(), 1), s.m(2));
    const t = {
      x: 7,
      m: s.m
    };
    console.log(t.m(1));
  }
  {
    const ms: Record<string, (this: {
      a: number;
    }) => number> = { get: function(this: {
      a: number;
    }) {
      return this.a;
    } };
    console.log(ms.get.call({ a: 4 }), ms["get"].call({ a: 5 }));
  }
  {
    const o: {
      f(this: {
        a: number;
      }): number;
    } = { f(this: {
      a: number;
    }) {
      return this.a;
    } };
    console.log(o.f.call({ a: 4 }));
  }
  {
    const k = "m" + 1;
    const o = {
      a: 3,
      [k](this: {
        a: number;
      }) {
        return this.a;
      },
      async z(this: {
        a: number;
      }) {
        await null;
        return this.a;
      },
      *g(this: {
        a: number;
      }) {
        yield this.a;
      }
    };
    console.log(o[k].call({ a: 1 }), await o.z(), await o.z.call({ a: 8 }), [...o.g()], [...o.g.call({ a: 9 })]);
  }
  {
    type Opts = {
      data: () => {
        a: number;
      };
      methods: Record<string, (this: {
        a: number;
      }) => number>;
    };
    function mk(o: Opts) {
      const d = o.data();
      return o.methods.get.call(d);
    }
    console.log(mk({
      data: () => ({ a: 4 }),
      methods: { get(this: {
        a: number;
      }) {
        return this.a;
      } }
    }));
  }
  {
    const o = {
      x: 1,
      m: function(this: {
        x: number;
      }) {
        return () => this.x;
      }
    };
    const b = o.m.bind(new P());
    console.log(o.m()(), b()());
  }
  interface HasX {
    x: number;
  }
  {
    const g = function* (this: HasX, n: number) {
      yield this.x;
      yield n;
    };
    console.log([...g.call({ x: 2 }, 3)]);
    const ag = async function* (this: HasX) {
      yield this.x;
    };
    for await (const v of ag.call({ x: 9 })) console.log(v);
  }
  {
    const h: Record<string, () => number> = {
      a() {
        return 1;
      },
      b() {
        return this.a() + 1;
      }
    };
    console.log(h.b());
  }
  {
    const o = {
      n: 2,
      *[Symbol.iterator]() {
        yield 4;
        yield this.n;
      }
    };
    for (const x of o) console.log(x);
    console.log([...o], Array.from(o));
    const [a, b] = o;
    console.log(a, b, Math.max(...o), new Set(o), new Map([[1, 2]]).size);
  }
  {
    let i = 0;
    const o = { [Symbol.iterator]() {
      return { next() {
        i++;
        return i < 4 ? {
          done: false as const,
          value: i
        } : {
          done: true as const,
          value: undefined
        };
      } };
    } };
    const r: number[] = [];
    for (const x of o) r.push(x);
    console.log(r);
  }
  {
    const o = { async *[Symbol.asyncIterator]() {
      yield 1;
      yield 2;
    } };
    for await (const x of o) console.log(x);
  }
  {
    const o = { [Symbol.iterator]: function() {
      return [1, 2][Symbol.iterator]();
    } };
    console.log([...o]);
  }
}
