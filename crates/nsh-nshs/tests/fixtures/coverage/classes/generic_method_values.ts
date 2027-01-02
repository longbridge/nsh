// Methods and generic methods as values.
const p = Promise.resolve(1);
console.log(typeof p.then, typeof p.finally, typeof new Map<string, number>().get);
class A {
  m(x: number) {
    return x + 1;
  }
  g<T>(x: T): T[] {
    return [x];
  }
  pair<T, U = string>(x: T, y: U): [T, U] {
    return [x, y];
  }
  static s() {
    return 1;
  }
}
class B extends A {
  g<T>(x: T): T[] {
    return [x, x];
  }
}
const a = new A();
const b: A = new B();
console.log(
  typeof a.m,
  typeof a.g,
  typeof A.s,
  A.s === A.s,
  a.g === a.g,
  a.m !== undefined,
);
const g: (x: number) => number[] = a.g;
console.log(g(3)[0] + 1);
const h: (x: string) => string[] = b.g;
console.log(h("s"));
console.log([1, 2].map(b.g), ["x"].map(a.g).length);
const pair: (x: number, y: boolean) => [number, boolean] = a.pair;
console.log(pair(1, true));
if (a.g) console.log("has g");
console.log(typeof console.log, typeof Math.max, Math.max === Math.max);
