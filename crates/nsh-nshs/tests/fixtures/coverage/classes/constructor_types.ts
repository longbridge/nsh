// Classes as values of constructor types.
export {};
class A<T> {
  constructor(public t: T) {}
}
interface Ctor {
  new <T>(t: T): A<T>;
}
const f = (c: Ctor) => new c(1).t;
console.log(f(A));
{
  class A<T> {
    constructor(public t: T) {}
  }
  type Ctor = new <T>(t: T) => A<T>;
  const f = (c: Ctor) => new c(1).t;
  console.log(f(A));
}
class Box<T> {
  constructor(public v: T, public n = 1) {}
  get() {
    return this.v;
  }
}
interface BoxCtor {
  new <T>(v: T, n?: number): Box<T>;
}
function two(C: BoxCtor) {
  return [
    new C(1).get() + 1,
    new C("a", 5).n,
    new C<string | null>(null).get()
  ];
}
console.log(two(Box));
const o = { make: Box as BoxCtor };
console.log(new o.make([1]).get().length);
class L<
  K,
  V
> {
  m = new Map<K, V>();
}
type LC = {
  new <
    K,
    V
  >(): L<K, V>;
};
const mk = (c: LC) => {
  const l = new c<string, number>();
  l.m.set("a", 1);
  return l;
};
console.log(mk(L), mk(L) instanceof L);
class P {
  x: number;
  constructor(x: number);
  constructor(s: string, r: number);
  constructor(a: number | string, r = 10) {
    this.x = typeof a === "number" ? a : parseInt(a, r);
  }
}
console.log(new P(3).x, new P("ff", 16).x);
{
  class A<T> {
    constructor(public t: T) {}
  }
  const C = A;
  const a = new C<number>(3);
  console.log(a.t);
  const D: new <T>(t: T) => A<T> = A;
  console.log(new D("x").t);
}
{
  class Box<T> {
    constructor(public v: T) {}
  }
  const B2 = Box;
  console.log(new B2(3).v, new B2("s").v);
  const mkBox = <T>(C: typeof Box, v: T) => new C(v);
  console.log(mkBox(Box, 4).v);
}
