// Lambdas passed where the parameter types use type parameters inferred
// from nothing else: checked with them once known (the constraint here).
type Component<P = {}> = (props: P) => string;
function mount<P extends object>(app: Component<P>, props?: P): number {
  return app(props ?? ({} as P)).length;
}
console.log(mount(() => "abc"), mount((p) => typeof p));
function apply<T>(f: (x: T) => T, v: T): T {
  return f(v);
}
console.log(apply((x) => x + 1, 2), apply((s) => s.toUpperCase(), "q"));
function later<T>(make: () => T): T[] {
  return [make(), make()];
}
console.log(later(() => 1).length, later(() => ({ a: "x" }))[0].a);
