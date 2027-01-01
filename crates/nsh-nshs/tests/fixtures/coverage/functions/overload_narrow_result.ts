// An overload whose result is narrower than the implementation's: both
// `set` run the same code, but take arguments of different types.
interface Signal<T> { (): T; set(v: T): void; }
function signal<T>(): Signal<T | undefined>;
function signal<T>(value: T): Signal<T>;
function signal<T>(value?: T): Signal<T | undefined> {
  let v = value;
  const read = () => v;
  read.set = (n: T | undefined): void => { v = n; };
  return read;
}
const a = signal<string>();
a.set("x");
console.log(a());
const b = signal<number>(3);
b.set(4);
console.log(b());
