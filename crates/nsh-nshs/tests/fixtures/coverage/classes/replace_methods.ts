// Methods cannot be replaced or deleted at run time: calls were compiled for
// the ones declared, so it is an error rather than a call of the old one.
class A {
  n = 1;
  f(): number { return this.n; }
  get x(): number { return this.n; }
}
class B extends A {}
interface I { f(): number }

function attempt(what: string, run: () => void): void {
  try {
    run();
    console.log(what, "done");
  } catch (e) {
    console.log(what, (e as Error).name + ": " + (e as Error).message);
  }
}

const a = new A();
const b = new B();
const i: I = { f() { return 1; } };
attempt("class", () => { (a as any).f = () => 2; });
attempt("inherited", () => { (b as any).f = () => 2; });
attempt("literal", () => { (i as any).f = () => 2; });
attempt("literal deleted", () => { delete (i as any).f; });
attempt("getter", () => { (a as any).x = 2; });
attempt("assign", () => { Object.assign(a, { f: () => 2 }); });
attempt("define", () => { Object.defineProperty(a, "f", { value: () => 2 }); });
attempt("prototype", () => { (A.prototype as any).f = () => 2; });
attempt("constructor", () => { (a.constructor as any).n = 2; });
// (No property of the object: nothing to delete.)
attempt("class deleted", () => { delete (a as any).f; });
attempt("other", () => { (a as any).g = () => 3; });
console.log(a.f(), b.f(), i.f(), (a as any).g(), Object.keys(a), Object.keys(i));
