// An override may take more optional parameters, wider parameter types or
// return a narrower type; calls through the base type still work.
class A {
  f(x: number): number {
    return x;
  }
  g(): number | undefined {
    return 1;
  }
  h(x: number): A {
    return this;
  }
}
class B extends A {
  f(x: number, s?: string): number {
    return x + 100;
  }
  g(): number {
    return 2;
  }
  h(x: string | number): B {
    console.log("B.h", typeof x, x);
    return this;
  }
}
class C extends B {
  f(x: number, s?: string): number {
    return x + 1000 + (s === undefined ? 0 : s.length);
  }
}
const xs: A[] = [new A(), new B(), new C()];
for (const a of xs) {
  console.log(a.f(1), a.g());
}
const b: B = new C();
console.log(b.f(1, "ab"), b.g());
const a: A = b;
a.h(5);
b.h("five");
