// `Object.getPrototypeOf`, `C.prototype`, `x.constructor`: one object per
// class.
class C {
  x = 1;
  m(a: number) {
    return this.x + a;
  }
  get v() {
    return 2;
  }
}
class D extends C {
  override m(a: number) {
    return super.m(a) * 2;
  }
}
const c = new C(),
  d = new D();
console.log(
  Object.getPrototypeOf(c) === C.prototype,
  Object.getPrototypeOf(d) === C.prototype,
  Object.getPrototypeOf(d) === D.prototype,
  Object.getPrototypeOf(D.prototype) === C.prototype,
);
const b = new Uint8Array(2);
console.log(
  Object.getPrototypeOf(b) === Uint8Array.prototype,
  Object.getPrototypeOf(b) === Object.getPrototypeOf(new Uint8Array(1)),
);
console.log(
  c.constructor.name,
  d.constructor.name,
  d.constructor === D,
  c.constructor === C,
  b.constructor.name,
);
console.log(
  C.prototype.m.call(c, 5),
  C.prototype.m.call(d, 5),
  C.prototype.m.apply(c, [6]),
);
const u: unknown = d;
console.log(
  Object.getPrototypeOf(u) === D.prototype,
  (u as object).constructor.name,
  (u as any).constructor.name,
);
console.log(
  [1].constructor.name,
  "x".constructor.name,
  {}.constructor.name,
  new Map().constructor.name,
  (5).constructor.name,
  new Error("x").constructor.name,
  new TypeError("x").constructor.name,
);
console.log(
  Object.getPrototypeOf({}) === Object.prototype,
  Object.getPrototypeOf([]) === Array.prototype,
  Object.getPrototypeOf(new Map()) === Map.prototype,
);
const isPlain = (x: unknown): boolean =>
  typeof x === "object" && x !== null && Object.getPrototypeOf(x) === Object.prototype;
console.log(
  isPlain({ a: 1 }),
  isPlain(c),
  isPlain([1]),
  isPlain(new Date()),
  isPlain(null),
  isPlain(JSON.parse("{}")),
);
console.log(
  Array.prototype.slice.call([1, 2, 3], 1),
  Object.prototype.toString.call([]),
  Object.prototype.hasOwnProperty.call({ a: 1 }, "a"),
);
