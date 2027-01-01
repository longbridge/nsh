// Classes of the same name in different blocks.
function f(n: number) {
  const out: string[] = [];
  if (n > 0) {
    class A {
      constructor(public v: number) {}
      hi() {
        return "pos" + this.v;
      }
    }
    out.push(new A(n).hi());
  } else {
    class A {
      constructor(public s: string) {}
      hi() {
        return "neg" + this.s;
      }
    }
    out.push(new A("q").hi());
  }
  class A {
    hi() {
      return "outer" + n;
    }
  }
  out.push(new A().hi());
  return out.join();
}
console.log(f(1), f(-1));
{
  class B {
    a = 1;
  }
  console.log(new B().a, new B());
}
{
  class B {
    b = "two";
  }
  console.log(new B().b, new B() instanceof B, B.name);
}
class B {
  c = 3;
}
console.log(new B().c);
