// `C.prototype.m.call(x)`, `x.constructor === C`,
// `Object.prototype.toString.call(x)`, generic and derived classes.
class Animal {
  name = "a";
  speak(this: Animal, loud = false): string {
    return this.name + (loud ? "!" : ".");
  }
  id<T>(x: T): T {
    return x;
  }
}
class Dog extends Animal {
  override name = "d";
  override speak(): string {
    return "woof";
  }
}
class Box<T> {
  constructor(public v: T) {}
  get(): T {
    return this.v;
  }
}
class Tag {
  constructor(public constructorName: string) {}
}
const own: { constructor: string } = { constructor: "mine" };
console.log(own.constructor, new Tag("t").constructor.name);
const pets: Animal[] = [new Animal(), new Dog()];
for (const p of pets)
  console.log(
    p.constructor.name,
    p.constructor === Animal,
    p.constructor !== Dog,
    Animal.prototype.speak.call(p),
    Animal.prototype.speak.call(p, true),
    Animal.prototype.speak.apply(p, [true]),
  );
const kind = pets[1].constructor;
console.log(kind === Dog, kind === pets[0].constructor, kind.name);
const args: [number] = [7];
console.log(Animal.prototype.id.call(pets[0], 3), Box.prototype.get.call(new Box("s")));
const bn = new Box(1),
  bs = new Box("x");
console.log(
  Object.getPrototypeOf(bn) === Object.getPrototypeOf(bs),
  Object.getPrototypeOf(bn) === Box.prototype,
  bn.constructor === Box,
  bn.constructor === bs.constructor,
);
console.log(
  String.prototype.toUpperCase.call("abc"),
  Array.prototype.concat.apply([1], [[2], [3]]),
  Map.prototype.has.call(new Map([[1, 2]]), 1),
);
const tag = (x: unknown): string => Object.prototype.toString.call(x);
console.log(
  [
    null,
    undefined,
    1,
    "s",
    true,
    [1],
    {},
    () => 1,
    new Map(),
    new Set(),
    new Date(),
    /x/,
    new TypeError("x"),
    new Dog(),
    Promise.resolve(1),
    new Uint8Array(1),
    10n,
  ]
    .map(tag)
    .join(" "),
);
function sameClass(a: object, b: object): boolean {
  return Object.getPrototypeOf(a) === Object.getPrototypeOf(b);
}
console.log(
  sameClass(pets[0], pets[1]),
  sameClass(new Dog(), pets[1]),
  sameClass({}, { a: 1 }),
  sameClass([1], {}),
  sameClass([1], ["a"]),
);
let depth = 0;
for (let p: any = new Dog(); p !== null; p = Object.getPrototypeOf(p)) depth++;
console.log(
  depth,
  Object.getPrototypeOf(Object.prototype),
  Object.getPrototypeOf(Object.getPrototypeOf(new Dog())).constructor.name,
);
try {
  Object.getPrototypeOf(null);
} catch (e) {
  console.log(e instanceof TypeError);
}
const err: any = new RangeError("r");
console.log(
  err.constructor === RangeError,
  err.constructor.name,
  err.constructor === Error,
);
const cls: any = Dog;
console.log(cls === Dog);
console.log(
  (3).constructor === Number,
  "s".constructor === String,
  [1].constructor === Array,
  { a: 1 }.constructor === Object,
  true.constructor === Boolean,
  new Map().constructor === Map,
);
