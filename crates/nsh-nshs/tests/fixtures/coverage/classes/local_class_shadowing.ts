// A local class reads the variables of its function, also when they hide
// module variables or global names.
const x = 1;
function f(): number {
  const x = 2;
  class C {
    m() {
      return x;
    }
  }
  return new C().m();
}
function g(): string {
  const JSON = "local";
  class D {
    m() {
      return JSON;
    }
  }
  return new D().m();
}
function h(p: number): number {
  class E {
    m() {
      return p + x + Math.max(1, 2);
    }
  }
  return new E().m();
}
{
  const y = 5;
  class K {
    m() {
      return y;
    }
  }
  console.log(new K().m());
}
console.log(f(), g(), h(10));
