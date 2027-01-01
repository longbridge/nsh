// A readonly field without a type has its literal's, and tells the classes
// of a union apart.
class Circle {
  readonly kind = "circle";
  r = 2;
}
class Square {
  readonly kind = "square";
  s = 3;
}
type Shape = Circle | Square;
function area(x: Shape): number {
  switch (x.kind) {
    case "circle":
      return x.r * x.r;
    case "square":
      return x.s * x.s;
  }
}
console.log(area(new Circle()), area(new Square()));
function name(x: Shape) {
  return x.kind === "circle" ? "r" + x.r : "s" + x.s;
}
console.log(name(new Square()));
class T {
  readonly n = 5;
  static readonly mode = "fast";
  readonly on = true;
}
const five: 5 = new T().n;
const mode: "fast" = T.mode;
console.log(five, mode, new T().on);
let v = new T().n;
v = 6;
let m = T.mode as string;
m = "slow";
const c = new Circle();
let k = c.kind;
console.log(v, m, k, JSON.stringify(c));
class Lit {
  readonly tags = ["a", "b"];
  readonly o = { x: 1 };
  readonly f = (n: number) => n + 1;
}
const l = new Lit();
l.tags.push("c");
l.o.x = 3;
console.log(l.tags, l.o, l.f(1));
abstract class Node0 {
  abstract readonly type: string;
}
class Num extends Node0 {
  readonly type = "num";
  constructor(readonly value: number) {
    super();
  }
}
class Bin<T extends Node0> extends Node0 {
  readonly type = "bin";
  constructor(
    readonly l: T,
    readonly r: T,
  ) {
    super();
  }
}
class Neg extends Num {
  extra = 1;
}
type N = Num | Bin<Num>;
function ev(n: N): number {
  if (n.type === "num") return n.value;
  return n.l.value + n.r.value;
}
console.log(ev(new Bin(new Num(1), new Neg(2))), ev(new Num(4)));
class Ok<T> {
  readonly ok = true;
  constructor(readonly value: T) {}
}
class Err {
  readonly ok = false;
  constructor(readonly error: string) {}
}
function un(r: Ok<number> | Err) {
  return r.ok ? r.value + 1 : r.error;
}
console.log(un(new Ok(1)), un(new Err("bad")));
