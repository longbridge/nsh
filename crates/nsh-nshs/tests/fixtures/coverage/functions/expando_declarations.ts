// Function declarations with properties: components, hoisting, functions in
// functions.
export function Comp(props: { title: string }) {
  return `<${props.title}>`;
}
Comp.displayName = "MyComp";
const names: string[] = [];
interface FC<P> {
  (props: P): string;
  displayName?: string;
}
function register<P>(c: FC<P>) {
  names.push(c.displayName ?? c.name);
  return c;
}
register(Comp);
const Arrow = (p: { a: number }) => "" + p.a;
const between = 5;
Arrow.displayName = "Arr" + between;
Arrow.defaultProps = { a: between };
register(Arrow);
register((p: { q: string }) => p.q);
console.log(names, Arrow(Arrow.defaultProps), Comp({ title: "t" }));

function later(n: number): number {
  if (n > 0) later.seen += n;
  return n > 0 ? later(n - 1) : 0;
}
later.seen = 0;
console.log(later(2), later.seen);
later(3);
console.log(later.seen);
function outer() {
  function inner(x: number) {
    return x * inner.factor;
  }
  inner.factor = 3;
  return inner;
}
const i1 = outer(),
  i2 = outer();
i1.factor = 10;
console.log(i1(2), i2(2));
type Fn = typeof Comp;
const c2: Fn = Comp;
console.log(c2.displayName, c2 === Comp);
type R = ReturnType<typeof Comp>;
const r: R = "x";
type PP = Parameters<typeof Comp>[0];
const pp: PP = { title: r };
console.log(pp);
