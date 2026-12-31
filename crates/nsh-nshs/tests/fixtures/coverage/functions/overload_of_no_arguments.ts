interface Signal<T> { (): T; set(v: T): void; }
function signal<T>(): Signal<T | undefined>;
function signal<T>(value: T, options?: { x?: number }): Signal<T>;
function signal<T>(value?: T, options?: { x?: number }): Signal<T> {
  let v = value as T;
  const read = (): T => v;
  read.set = (n: T): void => { v = n; };
  return read;
}
const a = signal<string>(); console.log(a()); a.set("x"); console.log(a()?.length);
const b = signal(3); b.set(b() + 1); console.log(b());
const c = signal<number[]>([], { x: 1 }); c.set([...c(), 1]); console.log(c().length);
const d = signal<number>(); console.log(d()); d.set(2); console.log(d());
const e = signal<number>(3) as Signal<number>; e.set(5); console.log(e());
