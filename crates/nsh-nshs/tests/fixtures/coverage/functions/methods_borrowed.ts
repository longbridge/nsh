// Methods of objects and classes where a function is expected.
export {};
const a = {
  n: 1,
  get() {
    return this.n;
  },
  inc() {
    this.n++;
    return this;
  }
};
const b = {
  ...a,
  n: 5
};
console.log(b.get(), a.get());
b.inc();
console.log(b.n, a.n, b.get());
{
  const a = {
    n: 1,
    get() {
      return this.n;
    }
  };
  const b = { n: 5 };
  console.log(a.get.call(b));
  const f = a.get;
  console.log(f.call(b));
}
{
  interface G {
    n: number;
    get(): number;
  }
  const a: G = {
    n: 1,
    get() {
      return this.n;
    }
  };
  const g = a.get;
  const b: G = {
    n: 7,
    get: g
  };
  console.log(b.get());
  const c = {
    n: 7,
    get: g
  };
  console.log(c.get());
  const d: G = {
    ...a,
    n: 8
  };
  console.log(d.get());
  const e: G = {
    n: 7,
    get: a.get
  };
  console.log(e.get());
  interface H {
    n: number;
    get: () => number;
  }
  const h: H = {
    n: 9,
    get: a.get
  };
  console.log(h.get());
}
{
  interface Shape {
    area(): number;
    label: string;
    describe(): string;
  }
  const base = {
    label: "base",
    area() {
      return 0;
    },
    describe() {
      return `${this.label}:${this.area()}`;
    }
  };
  const sq: Shape = {
    ...base,
    label: "sq",
    area() {
      return 4;
    }
  };
  console.log(sq.describe(), base.describe());
  const counter = {
    n: 0,
    inc(by = 1) {
      this.n += by;
      return this;
    },
    get double() {
      return this.n * 2;
    }
  };
  const c1 = Object.assign({}, counter, { n: 10 });
  c1.inc().inc(5);
  console.log(c1.n, counter.n);
  const xs = [1, 2].map((n) => ({
    ...counter,
    n
  }));
  xs[0].inc(3);
  console.log(xs.map((x) => x.n), counter.n);
  const handlers = {
    name: "h",
    on: function(x: {
      k: string;
    }) {
      return this.name + x.k;
    }
  };
  const h2 = {
    ...handlers,
    name: "h2"
  };
  console.log(h2.on({ k: "!" }), handlers.on.call({
    name: "z",
    on: handlers.on
  }, { k: "?" }));
  const an: any = {
    ...counter,
    n: 100
  };
  an.inc();
  console.log(an.n, counter.n);
  async function run() {
    const o = {
      v: 1,
      async go(p: Promise<number>) {
        const a = await p;
        return this.v + a;
      }
    };
    const q = {
      ...o,
      v: 2
    };
    console.log(await q.go(Promise.resolve(1)), await o.go(Promise.resolve(1)));
  }
  run();
  const free = base.describe;
  try {
    console.log(typeof free);
  } catch {}
}
{
  const o = {
    xs: [1, 2],
    total() {
      return this.xs.reduce((a, b) => a + b, 0);
    },
    get size() {
      return this.xs.length;
    },
    show() {
      return `${this.size}/${this.total()}`;
    }
  };
  const p = {
    ...o,
    xs: [
      5,
      6,
      7
    ]
  };
  console.log(p.total(), p.size, o.show());
  try {
    console.log(p.show());
  } catch (e) {
    console.log("err", (e as Error).message);
  }
}
{
  const o = { area() {
    return 4;
  } };
  const a: any = o;
  console.log(typeof a.area, a.area(), a["area"]());
  const f = a.area;
  console.log(f());
}
{
  interface Shape {
    area(): number;
    label: string;
  }
  const sq: Shape = {
    label: "sq",
    area() {
      return 4;
    }
  };
  const v = (sq as any) as {
    label: string;
    area: () => number;
  };
  console.log(v.label, typeof v.area);
  console.log(v.area());
}
{
  interface Shape {
    area(): number;
    label: string;
  }
  const sq: Shape = {
    label: "sq",
    area() {
      return 4;
    }
  };
  const v = (sq as any) as {
    label: string;
    area: () => number;
  };
  console.log(typeof (sq as any).area);
  console.log(v.label, typeof v.area);
  console.log(v.area());
}
{
  interface Named {
    name: string;
    hi(p: string): string;
  }
  const a: Named = {
    name: "a",
    hi(p) {
      return p + this.name;
    }
  };
  class K implements Named {
    constructor(public name: string) {}
    hi(p: string) {
      return p + this.name + "!";
    }
  }
  const b: Named = new K("k");
  console.log(a.hi.call(b, "x-"), a.hi.call({
    name: "z",
    hi: () => ""
  }, "y-"), a.hi.apply(b, ["w-"]), a.hi.bind(b)("q-"), b.hi.call(new K("j"), "1"));
}
{
  interface A {
    f: (n: number) => number;
  }
  class C {
    k = 2;
    f(n: number) {
      return n * this.k;
    }
  }
  const a: A = new C();
  console.log(a.f(2));
  const g = a.f;
  console.log(typeof g);
}
{
  interface M {
    f(n: number): number;
  }
  interface A {
    f: (n: number) => number;
  }
  class C {
    k = 2;
    f(n: number) {
      return n * this.k;
    }
  }
  const m: M = new C();
  const a: A = m;
  console.log(a.f(2));
}
{
  interface M {
    f(n: number): number;
  }
  const m: M = { f: (n) => n + 1 };
  const a: {
    f: (n: number) => number;
  } = m;
  console.log(a.f(2));
  const b: {
    f?: (n: number) => number;
  } = m;
  console.log(b.f?.(4));
}
{
  class C {
    k = 2;
    f(n: number) {
      return n * this.k;
    }
  }
  const b: {
    f?: (n: number) => number;
    k?: number;
  } = new C();
  console.log(b.f?.(4), b.k);
  const c: {
    f: (n: number) => number;
  } = new C();
  console.log(c.f(1));
  interface A {
    f: (n: number) => number;
  }
  const d: A = { f: (n) => n };
  const e: {
    f(n: number): number;
  } = d;
  console.log(e.f(9));
  const h: {
    f?: (n: number) => number;
  } = d;
  console.log(h.f?.(10));
}
{
  class C {
    k = 2;
    f(n: number) {
      return n * this.k;
    }
  }
  const c: {
    f: (n: number) => number;
  } = new C();
  console.log(c.f(1));
}
{
  interface Handlers {
    onOpen: (n: number) => string;
    onClose: () => void;
    title: string;
  }
  class Base {
    title = "t";
    log: string[] = [];
    onOpen(n: number) {
      return `${this.title}${n}`;
    }
    onClose() {
      this.log.push("closed");
    }
  }
  class Sub extends Base {
    onOpen(n: number) {
      return "sub" + super.onOpen(n);
    }
  }
  function run(h: Handlers) {
    h.onClose();
    return h.onOpen(1) + h.onOpen(2) + h.title;
  }
  const s = new Sub();
  console.log(run(new Base()), run(s), s.log, run({
    title: "x",
    onOpen: (n) => "lit" + n,
    onClose() {}
  }));
  class Impl implements Handlers {
    title = "i";
    onOpen(n: number) {
      return "impl" + n;
    }
    onClose() {}
  }
  console.log(run(new Impl()));
  const o = {
    title: "o",
    onOpen(n: number) {
      return this.title + n;
    },
    onClose() {}
  };
  console.log(run(o));
  const hs: Handlers[] = [
    new Impl(),
    o,
    s
  ];
  console.log(hs.map((h) => h.onOpen(5)).join());
  type Setter = {
    set: (k: string, v: number) => unknown;
    size: number;
  };
  const m: Setter = new Map<string, number>();
  m.set("a", 1);
  console.log(m.size);
  const p: {
    push: (n: number) => number;
  } = [1, 2];
  console.log(p.push(3));
}
{
  function f() {
    const p: {
      push: (n: number) => number;
    } = [1, 2];
    console.log(p.push(3));
  }
  f();
  function g(p: {
    push: (n: number) => number;
  }) {
    console.log(p.push(3));
  }
  const xs = [1];
  g(xs);
  console.log(xs.length);
}
{
  class C {
    k = 1;
    f(n: number) {
      return n + this.k;
    }
  }
  function r(p: {
    f: (n: number) => number;
  }) {
    return p.f(2);
  }
  console.log(r(new C()));
  interface S {
    push: (n: number) => number;
  }
  const s: S = [1];
  console.log(s.push(4));
}
