// `new.target`.
export {};
class A {
  n: string;
  constructor() {
    this.n = new.target.name;
  }
}
class B extends A {}
console.log(new B().n, new A().n);
function F() {
  return new.target === undefined;
}
console.log(F());
abstract class Shape {
  kind: string;
  constructor() {
    if (new.target === Shape) throw new TypeError("abstract!");
    this.kind = new.target.name;
    const f = () => new.target.name + "?";
    console.log(f(), (function() {
      return new.target;
    })());
  }
}
class Circle extends Shape {
  r = 1;
  constructor(public own = new.target.name) {
    super();
  }
}
class Dot extends Circle {}
console.log(new Circle(), new Dot().kind, new Dot().own);
class E1 extends Error {
  constructor(m: string) {
    super(m);
    Object.setPrototypeOf(this, new.target.prototype);
    this.name = new.target.name;
  }
}
class E2 extends E1 {}
class E3 extends Error {
  constructor(m: string) {
    super(m);
    Object.setPrototypeOf(this, E3.prototype);
    this.name = "E3";
  }
}
const e = new E2("x");
console.log(e instanceof E2, e instanceof E1, e.name, e.message, String(new E3("q")), new E3("q") instanceof E3);
class Single {
  static one?: Single;
  constructor() {
    if (new.target !== Single) console.log("sub");
  }
}
new Single();
new class S2 extends Single {}();
