// Fields a subclass declares again: its values, and its types where it is
// used.
class A {
  x: number = 1;
  y?: string;
  constructor() {
    console.log("A", this.x);
  }
  show() {
    return this.x;
  }
}
class B extends A {
  x: number = 2;
  declare y: string;
  z = this.x + 1;
  constructor() {
    super();
    console.log("B", this.x, this.z);
  }
}
console.log(new B().show(), new B());
class R {
  readonly kind: string = "r";
  protected n = 1;
  get() {
    return this.n;
  }
}
class R1 extends R {
  readonly kind = "r1";
  n = 5;
}
const r = new R1();
console.log(r.kind, r.get(), r.n);
class Animal {
  name = "animal";
}
class Dog extends Animal {
  bark() {
    return this.name + " woof";
  }
}
class Owner {
  pet: Animal = new Animal();
  count?: number;
  pets: Animal[] = [];
  say: (n: number) => unknown = (n) => n;
}
class DogOwner extends Owner {
  pet = new Dog();
  count = 3;
  pets: Dog[] = [new Dog()];
  say = () => "dog";
  constructor(readonly extra: number) {
    super();
    this.count += extra;
  }
}
const o = new DogOwner(4);
console.log(
  o.pet.bark(),
  o.count.toFixed(1),
  o.pets[0].bark(),
  o.say(),
  (o as Owner).say(1),
);
const base: Owner = o;
base.pet.name = "rex";
console.log(o.pet.bark(), base.count, o);
class Third extends DogOwner {
  say = () => "third";
  get twice() {
    return this.count * 2;
  }
}
console.log(new Third(1).say(), new Third(1).twice, JSON.stringify(new Third(2)));
class P1 {
  constructor(public id: number | string) {}
}
class P2 extends P1 {
  constructor(public id: number) {
    super("p1");
  }
}
const p = new P2(5);
console.log(p.id + 1, (p as P1).id);
class Cell<T> {
  value: T | undefined = undefined;
  tag = "cell";
}
class NumCell extends Cell<number> {
  value = 9;
  tag = "num";
}
console.log(new NumCell().value * 2, new NumCell());
function local(k: number) {
  class L {
    v = k;
    w = "l";
  }
  class M extends L {
    v = k + 1;
    w = "m";
  }
  return new M();
}
console.log(local(1), local(5).v);
class HttpError extends Error {
  name = "HttpError";
  readonly code: number = 404;
}
class NotFound extends HttpError {
  name = "NotFound";
  message = "nothing";
}
console.log(
  new HttpError("x").name,
  String(new HttpError("m")),
  String(new NotFound()),
  new NotFound().code,
);
{
  class Impl {
    on = (x: number) => x * 2;
  }
  class Impl2 extends Impl {
    on = () => 7;
  }
  console.log(new Impl2().on());
  const i: Impl = new Impl2();
  console.log(i.on(1));
  function f(h: Impl) {
    return h.on(1);
  }
  console.log(f(new Impl2()));
  interface H {
    on: (x: number, y: string) => number;
  }
  const h: H = new Impl2();
  console.log(h.on(1, "a"));
  const j: H = i;
  console.log(j.on(1, "a"));
  const u: unknown = i;
  console.log((u as Impl2).on(), (u as H).on(1, "a"));
  console.log(i);
}
{
  class A {
    on = (x: number) => x * 2;
    n = 1;
    o = { a: 1 };
  }
  class B extends A {
    on = () => 7;
    n = 2;
    o = { a: 2, b: 3 };
  }
  const b = new B();
  console.log(b.on(), b.n, b.o.a);
  class C extends A {
    on = (x: number) => x * 3;
  }
  console.log(new C().on(1));
}
