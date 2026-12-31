// `super.x` of accessors, and methods and constructors standing for ones of
// another signature.
class A {
  private _v = 1;
  get v() {
    return this._v;
  }
  set v(x: number) {
    this._v = x * 10;
  }
  get g() {
    return "Ag";
  }
  hi(n: string, p = "!") {
    return "A.hi " + n + p + this.v;
  }
  static make(k = 3) {
    return "A.make" + k;
  }
}
class B extends A {
  get v() {
    return super.v + 1;
  }
  set v(x: number) {
    super.v = x;
    super.v += 1;
  }
  get g() {
    const f = () => super.g + "/" + super.hi("arrow");
    return f();
  }
  hi(n: string, p = "?") {
    return "B.hi " + super.hi(n, p) + " " + [1].map(() => super.hi(n))[0];
  }
}
const b = new B();
console.log(b.v);
b.v = 5;
console.log(b.v, b.g, b.hi("x"), b.hi("x", "."));
// constructors and static methods with default values as values
class P {
  constructor(
    public x: number,
    public y = 2,
    ...z: number[]
  ) {
    this.y += z.length;
  }
  static of(a: number, b = 5) {
    return new P(a, b);
  }
}
const mk: new (x: number) => P = P;
const mk2: new (x: number, y: number) => P = P;
const mk3: new (x: number, y?: number, ...z: number[]) => { x: number; y: number } = P;
console.log(new mk(1).y, new mk2(1, 3).y, new mk3(1).y, new mk3(1, 9, 1, 1).y);
const of = P.of;
console.log(
  of(1).y,
  of(1, 7).y,
  [1, 2]
    .map(P.of)
    .map((p) => p.y)
    .join(),
);
const K: { of(a: number): P } = P;
console.log(K.of(3).y);
// rest parameters both ways
const r1: (...a: number[]) => string = (a: number, b?: number) => a + "," + b;
const r2: (a: number, b: number) => string = (...a: number[]) => a.join("+");
const r3: (a: number, ...b: number[]) => string = (...a: number[]) => a.join("+");
const r4: (...a: number[]) => string = (a: number, ...b: number[]) =>
  a + ":" + b.join("+");
console.log(r1(1), r1(1, 2, 3), r2(1, 2), r3(1), r3(1, 2, 3), r4(1), r4(1, 2, 3));
interface Emit {
  emit(type: string, ...args: number[]): string;
}
class E1 implements Emit {
  emit(type: string, a?: number, b?: number) {
    return type + a + b;
  }
}
class E2 implements Emit {
  emit(type: string) {
    return type;
  }
}
class E3 implements Emit {
  emit(type: string, ...args: number[]) {
    return type + args.length;
  }
}
for (const e of [new E1(), new E2(), new E3()] as Emit[])
  console.log(e.emit("t"), e.emit("t", 1), e.emit("t", 1, 2, 3));
// a wider parameter, a narrower one (methods are bivariant), another result
interface Animal {
  name: string;
}
class Dog {
  name = "d";
  bark = 1;
}
interface H {
  handle(a: Animal): Animal | undefined;
  n(): number | string;
}
class H1 implements H {
  handle(a: Dog) {
    return a;
  }
  n() {
    return 1;
  }
}
const h: H = new H1();
console.log(h.handle(new Dog())?.name, h.n());
type Cb = (m: string, level?: number) => void;
const log: Cb = (m, level = 1) => console.log(m, level);
log("a");
log("b", 2);
function run(cb: (n: number, s: string) => string) {
  return cb(1, "s");
}
console.log(
  run((n, s = "dflt") => n + s),
  run((n: number | string) => typeof n),
  run(() => "none"),
);
interface Beast {
  name: string;
}
interface Cat extends Beast {
  purr: number;
}
function asCat(b: Beast) {
  return (b as Cat).purr;
}
const cat = { name: "c", purr: 4 };
console.log(asCat(cat), (h.handle(new Dog()) as Dog).bark);
