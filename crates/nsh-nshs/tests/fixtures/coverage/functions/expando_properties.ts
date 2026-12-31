// Properties assigned to a function right after its declaration make a
// function with properties (TypeScript's expando functions), as tsc types
// them; the functions may refer to it.
interface Signal<T> {
  (): T;
  set(v: T): void;
  update(f: (v: T) => T): void;
}
function signal<T>(v: T): Signal<T> {
  let cur = v;
  const read = (): T => cur;
  read.set = (n: T): void => {
    cur = n;
  };
  read.update = (f: (v: T) => T): void => {
    read.set(f(read()));
  };
  return read;
}
const a = signal(1);
a.update((x) => x + 1);
const h = signal<number[]>([]);
h.update((xs) => [a(), ...xs]);
console.log(a(), h().length, h()[0]);
// Through `any`: a function, called with its function.
const d: any = a;
console.log(typeof d, d());
d.set(10);
console.log(a());
// As the function type it extends.
const fns: (() => number)[] = [a, () => 3];
console.log(fns[0]() + fns[1]());
// Without an interface: the inferred type.
const counter = (): number => 7;
counter.label = (): string => "seven";
console.log(counter(), counter.label());
