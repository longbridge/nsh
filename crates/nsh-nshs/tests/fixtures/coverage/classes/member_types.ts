// The types of the members of classes.
export {};
class A {
  #v = 1;
  get p() {
    return this.#v;
  }
}
const x: A["p"] = 3;
console.log(x);
{
  class A {
    v = 1;
    m(n: number) {
      return n + this.v;
    }
  }
  const x: A["m"] = (n) => n + 1;
  console.log(x(2));
}
{
  class A {
    v = 1;
    m(n: number) {
      return n + this.v;
    }
  }
  const o: Pick<A, "v" | "m"> = {
    v: 1,
    m: (n) => n + 1
  };
  console.log(o.m(2));
}
{
  class A {
    v = 1;
    get p() {
      return this.v;
    }
  }
  type K = keyof A;
  const ks: K[] = ["v", "p"];
  console.log(ks);
}
{
  class A {
    #v = 1;
    private z = 1;
    ro = "a";
    get p() {
      return this.#v;
    }
    m(n: number) {
      return n;
    }
    g<T>(x: T): T {
      return x;
    }
  }
  type K = keyof A;
  const ks: K[] = [
    "ro",
    "p",
    "m",
    "g"
  ];
  console.log(ks);
  type P = Pick<A, "ro" | "p" | "m">;
  const o: P = {
    ro: "x",
    p: 3,
    m: (n) => n + 1
  };
  console.log(o.m(2), o.p);
  interface I {
    a: number;
    m(x: string): number;
  }
  const f: I["m"] = (x) => x.length;
  console.log(f("abc"));
  type KI = keyof I;
  const ki: KI[] = ["a", "m"];
  console.log(ki);
}
{
  class P {
    private s = 1;
    x = 1;
    get y() {
      return this.x + 1;
    }
    m(n: number) {
      return n * this.x;
    }
    id<T>(t: T): T {
      return t;
    }
  }
  const r: Readonly<P> = new P();
  console.log(r.m(3), r.y);
  const part: Partial<P> = new P();
  console.log(part.m?.(4), part.x, part.y);
  const part2: Partial<P> = { x: 5 };
  console.log(part2.x, part2.m, part2.y);
  interface Shape {
    name: string;
    area(scale: number): number;
    tag?: string;
  }
  const s: Shape = {
    name: "sq",
    area: (k) => 4 * k
  };
  const pick: Pick<Shape, "area"> = s;
  console.log(pick.area(2));
  const om: Omit<Shape, "name"> = s;
  console.log(om.area(3), om.tag);
  const req: Required<Shape> = {
    ...s,
    tag: "t"
  };
  console.log(req.tag, req.area(1));
  function get<
    T,
    K extends keyof T
  >(o: T, k: K): T[K] {
    return o[k];
  }
  console.log(get(s, "name"), get(s, "area")(5));
  type Fns<T> = { [K in keyof T]: T[K] extends (...a: any[]) => any ? K : never }[keyof T];
  const fk: Fns<Shape> = "area";
  console.log(fk);
  type Args = Parameters<Shape["area"]>;
  const as: Args = [3];
  console.log(s.area(...as));
  type R = ReturnType<P["m"]>;
  const rr: R = 3;
  console.log(rr);
  console.log(Object.values(s).length, Object.keys(new P()), Object.values({
    a: 1,
    b: "x"
  }), Object.entries({ q: true }));
  const spy = (o: Shape, k: keyof Shape) => k in o;
  console.log(spy(s, "area"), spy(s, "tag"));
}
{
  class P {
    x = 1;
    get y() {
      return this.x + 1;
    }
    m(n: number) {
      return n * this.x;
    }
  }
  const p = new P();
  const a: any = p;
  console.log(a.m(3), a.y, typeof a.m);
  const f = a.m;
  console.log(typeof f);
  type K = "x" | "y";
  const ks: K[] = ["x", "y"];
  for (const k of ks) console.log(p[k]);
  const u: unknown = p;
  const w = u as {
    m?: (n: number) => number;
    y?: number;
  };
  console.log(w.m?.(5), w.y);
  const l: any = { m(n: number) {
    return n;
  } };
  const lw = l as {
    m?: (n: number) => number;
  };
  console.log(lw.m?.(5));
  const str: any = "hello";
  const sl = str.slice;
  console.log(typeof sl, str.nope);
  const arr: any = [
    3,
    1,
    2
  ];
  const jn = arr.map;
  console.log(typeof jn, arr.length, str.length);
  if (a.m) console.log(a.m(1));
  console.log(a.m?.(6), a.zz === undefined, (a.m as (n: number) => number)(7));
}
{
  class A {
    static s(x: number) {
      return x + 1;
    }
    static n = 5;
    m(a: string) {
      return a.length;
    }
  }
  const f: typeof A.s = (x) => x * 2;
  const n: typeof A.n = 3;
  console.log(f(2), n);
  type S = (typeof A)["s"];
  const g: S = A.s;
  console.log(g(1));
  type P = Parameters<typeof A.s>;
  const p: P = [4];
  console.log(p);
  type M = A["m"];
  const m: M = (a) => a.length;
  console.log(m("abc"));
  type R = ReturnType<typeof A.prototype.m>;
  const r: R = 3;
  console.log(r);
  class B extends A {}
  const h: typeof B.s = B.s;
  console.log(h(8));
}
