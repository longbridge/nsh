// Local classes of generic functions: one for each type argument, with the
// variables they capture.
function mk<T>(x: T) {
  class K {
    constructor(public v: T) {}
    get(): T {
      return this.v;
    }
    other(): K {
      return new K(x);
    }
  }
  return new K(x);
}
console.log(mk(1).get() + 1, mk("s").other().get().length, mk("s"));
function gen<T>(t: T) {
  class A {
    t = t;
  }
  const K = A;
  return [new K(), new K() instanceof A] as const;
}
console.log(gen(1), gen("s"));
function ownParams(k: number) {
  class A<U> {
    constructor(public u: U) {}
    m() {
      return k;
    }
  }
  return new A("s").m() + new A(3).u;
}
console.log(ownParams(1));
