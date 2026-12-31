// Overloads of functions, methods and interfaces.
export {};
interface Store {
  get<T>(key: string): T | undefined;
  get<T>(key: string, fallback: T): T;
  on(e: "a", f: (n: number) => void): void;
  on<K extends string>(e: K, f: (s: string) => void): void;
  map<A>(x: A[]): A[];
  map<
    A,
    B
  >(x: A[], f: (a: A) => B): B[];
}
const m = new Map<string, any>([["x", 1]]);
const s: Store = {
  get(key: string, fallback?: any): any {
    return m.get(key) ?? fallback;
  },
  on(e: string, f: (x: any) => void) {
    f(e === "a" ? 7 : e);
  },
  map(x: any[], f?: (a: any) => any): any[] {
    return f ? x.map(f) : x;
  }
};
const a: number | undefined = s.get<number>("x");
const b = s.get("q", "dflt");
console.log(a, b.length, s.get("zz"));
s.on("a", (n) => console.log(n + 1));
s.on("bcd", (t) => console.log(t.length));
console.log(s.map([1, 2]), s.map([1, 2], (n) => "s" + n).map((t) => t.length));
abstract class Base {
  abstract find<T>(k: T): T;
  abstract find<T>(k: T, n: number): T[];
}
class D extends Base {
  find(k: any, n?: number): any {
    return n === undefined ? k : Array.from({ length: n }, () => k);
  }
}
const base: Base = new D();
console.log(base.find("k").length, base.find(2, 3).map((x) => x * 2));
interface Ext extends Store {
  extra: number;
}
const ext: Ext = {
  ...s,
  extra: 1
};
console.log(ext.get("x", 9) + 1);
function map<A>(x: A[]): A[];
function map<
  A,
  B
>(x: A[], f: (a: A) => B): B[];
function map(x: any[], f?: (a: any) => any): any[] {
  return f ? x.map(f) : x;
}
console.log(map([1, 2]), map([1, 2], (n) => "s" + n).map((t) => t.length));
class M {
  map<A>(x: A[]): A[];
  map<
    A,
    B
  >(x: A[], f: (a: A) => B): B[];
  map(x: any[], f?: (a: any) => any): any[] {
    return f ? x.map(f) : x;
  }
}
const m2 = new M();
console.log(m2.map([1, 2]), m2.map([1, 2], (n) => "s" + n).map((t) => t.length));
{
  abstract class B {
    abstract f(x: number): number;
    abstract f(x: string): string;
  }
  class D extends B {
    f(x: any): any {
      return x;
    }
  }
  const b: B = new D();
  console.log(b.f(1) + 1, b.f("a").length);
  declare class Q {
    f(x: number): number;
    f<T>(x: T, y: number): T;
  }
  abstract class V<T> {
    abstract on(e: "a", f: (x: T) => void): void;
    abstract on(e: "b"): void;
    abstract put(...xs: number[]): number;
    abstract put(s: string): string;
    run() {
      this.on("b");
      console.log(this.put("w"), this.put(1, 2, 3));
    }
  }
  class W extends V<number> {
    on(e: "a" | "b", f?: (x: number) => void): void {
      console.log(e);
      if (f) f(4);
    }
    put(...xs: any[]): any {
      return xs.length === 1 ? xs[0] + "!" : xs.length;
    }
  }
  const w: V<number> = new W();
  w.on("a", (x) => console.log(x + 1));
  w.run();
  class E2 extends B {
    f(x: number): number;
    f(x: string): string;
    f(x: number | string): number | string {
      return typeof x === "number" ? x * 2 : x + x;
    }
  }
  const e2: B = new E2();
  console.log(e2.f(4) + 1, e2.f("ab").length, new E2().f("q").length);
}
class P {
  put(...xs: number[]): number;
  put(s: string): string;
  put(...xs: any[]): any {
    return xs.length === 1 ? xs[0] + "!" : xs.length;
  }
}
const p = new P();
console.log(p.put("w"), p.put(1, 2, 3));
{
  interface Store {
    get(key: string): number;
  }
  const s: Store = { get(k: string) {
    return k.length;
  } };
  interface Ext extends Store {
    extra: number;
  }
  const ext: Ext = {
    ...s,
    extra: 1
  };
  console.log(ext.get("abc"));
  interface S2 {
    get(key: string): number;
    get(key: number): string;
  }
  const s2: S2 = { get(k: any): any {
    return typeof k === "string" ? 1 : "n";
  } };
  const e2: S2 & {
    extra: number;
  } = {
    ...s2,
    extra: 1
  };
  console.log(e2.get("abc") + 1, e2.get(1).length);
}
{
  abstract class P {
    abstract put(...xs: number[]): number;
    abstract put(s: string): string;
    run() {
      console.log(this.put("w"), this.put(1, 2, 3));
    }
  }
  class W extends P {
    put(...xs: any[]): any {
      return xs.length === 1 ? xs[0] + "!" : xs.length;
    }
  }
  new W().run();
  const p: P = new W();
  console.log(p.put("w"), p.put(1, 2, 3));
}
{
  type G = {
    (a: number): string;
    (a: string): number;
  };
  const g: G = ((a: any) => typeof a === "number" ? "n" : 1) as G;
  console.log(g(1), g("s"));
  interface L {
    on(e: "a", f: (n: number) => void): void;
    on(e: string, ...r: any[]): void;
  }
  class Q implements L {
    on(e: string, ...r: any[]): void {
      console.log(e, r.length);
    }
  }
  const q: L = new Q();
  q.on("a", (n) => {});
  q.on("z", 1, 2);
}
interface Pick2 {
  (sel: string): string;
  (n: number, m: number): number;
  readonly tag?: string;
}
interface Fmt {
  (n: number): string;
  (s: string, up: boolean): string;
}
function impl(n: number): string;
function impl(s: string, up: boolean): string;
function impl(x: any, up?: boolean): string {
  return typeof x === "number" ? "#" + x : up ? x.toUpperCase() : x;
}
const f: Fmt = impl;
console.log(f(3), f("ab", true));
function use(g: Fmt) {
  return [1, 2].map((n) => g(n)).join() + g("z", false);
}
console.log(use(f), use(impl));
class Em {
  private hs: Record<string, ((...a: any[]) => void)[]> = {};
  on(e: "n", h: (n: number) => void): this;
  on(e: string, h: (...a: any[]) => void): this;
  on(e: string, h: (...a: any[]) => void): this {
    (this.hs[e] ??= []).push(h);
    return this;
  }
  emit(e: string, ...a: any[]) {
    for (const h of this.hs[e] ?? []) h(...a);
  }
}
interface IEm {
  on(e: "n", h: (n: number) => void): IEm;
  on(e: string, h: (...a: any[]) => void): IEm;
  emit(e: "n", n: number): void;
  emit(e: string, ...a: any[]): void;
}
const em: IEm = new Em();
em.on("n", (n) => console.log(n + 1)).on("q", (a, b) => console.log(a, b));
em.emit("n", 1);
em.emit("q", 1, "x");
em.emit("q", ...[5, 6]);
type C2 = {
  (a: number): number;
  (a: string): string;
};
const id: C2 = (a: any) => a;
const r1: number = id(1);
const r2: string = id("s");
console.log(r1, r2);
class A {
  g(a: number): Generator<number>;
  g(a: string): Generator<string>;
  *g(a: any): Generator<any> {
    yield a;
  }
}
for (const x of new A().g("s")) console.log(x);
{
  function g(a: number): Generator<number>;
  function g(a: string): Generator<string>;
  function* g(a: any): Generator<any> {
    yield a;
  }
  for (const x of g(1)) console.log(x);
}
