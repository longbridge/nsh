// Static members inherited and set through a subclass.
export {};
class Base {
  static count = 0;
  static tag = "base";
  static inc() {
    this.count += 1;
    return this.count;
  }
  static who() {
    return this.tag;
  }
  static make() {
    return new this();
  }
  hi() {
    return "b";
  }
}
class Sub extends Base {
  static tag = "sub";
  hi() {
    return "s";
  }
}
Sub.inc();
console.log(Base.count, Sub.count, Sub.who(), Base.who(), Sub.make().hi(), Base.make().hi());
Sub.count = 9;
console.log(Base.count, Sub.count);
Base.count = 4;
console.log(Base.count, Sub.count);
class A {
  static one?: A;
  static n: number;
  static s: string | null;
  static get(): A {
    return A.one ??= new A();
  }
  id = 1;
  step(by = this.id, name = this.constructor.name) {
    return by + name;
  }
}
console.log(A.one, A.get() === A.get(), A.n, A.s);
A.n = 3;
console.log(A.n, new A().step(), new A().step(4));
{
  class A {
    static [k: string]: number;
  }
  A["y"] = 2;
  console.log(A["y"]);
}
class R {
  static [k: string]: number | Function;
  static known = 1;
  static set(k: string, v: number) {
    this[k] = v;
  }
}
R["y"] = 2;
R.z = 3;
R.set("w", 5);
console.log(R["y"], R.z, R.known, R["known"], R.w, R["none"]);
