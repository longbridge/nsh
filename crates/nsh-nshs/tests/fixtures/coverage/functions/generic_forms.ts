// The forms of generic functions and methods.
export {};
const id = <T>(x: T): T => x;
console.log(id(1), id("a"));
const o = { f: <T>(x: T) => [x] };
console.log(o.f(2), o.f("b"));
function use(f: <T>(x: T) => T) {
  return [f(1), f("a")];
}
console.log(use(<T>(x: T) => x));
console.log(use((x) => x));
interface Box<T = string> {
  v: T;
}
const b: Box = { v: "s" };
function f<T extends {
  length: number;
} = string>(x: T): number {
  return x.length;
}
console.log(b.v, f("abc"), f([1, 2]));
class S<
  K extends string,
  V = K
> {
  m = new Map<K, V>();
}
console.log(new S<"a">().m.size);
{
  const id = function<T>(x: T): T {
    return x;
  };
  console.log(id(1), id("a"));
}
{
  const o = { id<T>(x: T): T {
    return x;
  } };
  console.log(o.id(1), o.id("a"));
}
{
  function mk() {
    return <T>(x: T) => [x, x];
  }
  const f = mk();
  console.log(f(1), f("a"));
}
interface Shape {
  move(dx: number): this;
  pick<T>(v: T): this;
  next: this | null;
}
interface Circle extends Shape {
  r: number;
  grow(): this;
}
class Impl implements Shape {
  x = 0;
  next: this | null = null;
  move(dx: number): this {
    this.x += dx;
    return this;
  }
  pick<T>(v: T): this {
    return this;
  }
}
class Round extends Impl implements Circle {
  r = 1;
  grow(): this {
    this.r *= 2;
    return this;
  }
}
const c: Circle = new Round();
console.log(c.move(2).grow().move(3).r, c.pick(1).grow().r, c.next?.r);
const s: Shape = c;
console.log((s.move(1) as Impl).x);
interface I {
  f<T>(v: T, n?: number): number;
  g<T>(v: T, s: number): number | string;
  h<T>(...xs: T[]): T[];
  k<T>(v: T): T | undefined;
  d<T>(v: T, by?: string): string;
}
class A implements I {
  f<T>(v: T, n = 1) {
    return n;
  }
  g<T>(v: T, s: number | string) {
    return s === 5 ? 7 : 8;
  }
  h<T>(...xs: T[]) {
    return xs;
  }
  k<T>(v: T): T {
    return v;
  }
  d<T>(v: T, by = "q" + v) {
    return by;
  }
}
class B extends A {
  override f<T>(v: T, n = 2) {
    return n * 10;
  }
}
for (const i of [new A(), new B()] as I[]) {
  console.log(i.f("a", 5), i.f(1), i.g("a", 5), i.h(1, 2, 3), i.h<string>(), i.k(4), i.k("z"), i.d(1), i.d("x", "y"));
  const xs = ["a", "b"];
  console.log(i.h(...xs));
}
class C {
  f<T>(v: string, n: boolean) {
    return 1;
  }
  g() {}
}
console.log(new C().f("a", true));
{
  interface Col {
    get<K extends string>(k: K): K;
    get<K extends number>(k: K, d: string): string;
  }
  class CC implements Col {
    get(k: any, d?: any): any {
      return d === undefined ? k : d + k;
    }
  }
  const c: Col = new CC();
  console.log(c.get("q"), c.get(3, "d"));
}
{
  interface Q {
    get(k: string): string;
    get<T>(k: string, d: T): T | string;
    pick<A>(a: A): A[];
    pick<
      A,
      B
    >(a: A, b: B): [A, B];
  }
  class I implements Q {
    get(k: string): string;
    get<T>(k: string, d: T): T | string;
    get(k: string, d?: unknown): any {
      return k === "x" ? "X" : d ?? "none";
    }
    pick<A>(a: A): A[];
    pick<
      A,
      B
    >(a: A, b: B): [A, B];
    pick(...a: any[]): any {
      return a;
    }
  }
  const q: Q = new I();
  console.log(q.get("x"), q.get("y"), q.get("y", 5), q.pick(1), q.pick(1, "b"));
}
