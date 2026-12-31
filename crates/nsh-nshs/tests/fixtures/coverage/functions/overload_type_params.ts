// Overloads whose type parameters stand for other parts of the
// implementation's: its result checked as it is used.
interface Signal<T> {
  (): T;
  set(v: T): void;
}
function signal<T>(): Signal<T | undefined>;
function signal<T>(initial: T): Signal<T>;
function signal<T>(initial?: T): Signal<T | undefined> {
  let v = initial;
  return Object.assign(() => v, {
    set(n: T | undefined) {
      v = n;
    },
  });
}
const a = signal<number>();
console.log(a());
a.set(3);
console.log(a());
const b = signal(5);
b.set(b() + 1);
console.log(b());
const c = signal<string | null>(null);
c.set("x");
console.log(c());
function useRef<T>(v: T): { current: T };
function useRef<T>(v: T | null): { readonly current: T | null };
function useRef<T = undefined>(): { current: T | undefined };
function useRef<T>(v?: T | null) {
  return { current: v };
}
const r1 = useRef(1);
r1.current += 1;
console.log(r1.current);
const r2 = useRef<string>(null);
console.log(r2.current);
const r3 = useRef<string>();
r3.current = "z";
console.log(r3.current);
const r4 = useRef();
console.log(r4.current);
function get<K extends string>(k: K): K;
function get<A, B>(a: A, b: B): [A, B];
function get(a: unknown, b?: unknown): unknown {
  return b === undefined ? a : [a, b];
}
console.log(get("k"), get(1, "b")[1].length);
function opt<T = string>(v?: T): T[] {
  return v === undefined ? [] : [v];
}
const oo = opt();
oo.push("s");
console.log(oo, opt(1));
interface Signal<T> {
  (): T;
  set(v: T): void;
  peek?: T;
}
function mk<T>(initial?: T): Signal<T | undefined> {
  let v = initial;
  return Object.assign(() => v, {
    set(n: T | undefined) {
      v = n;
    },
  });
}
const s = mk<number>(1) as Signal<number>;
s.set(s() + 1);
console.log(s());
class Store {
  v: number | undefined = 1;
  get(): number | undefined {
    return this.v;
  }
  name = "s";
}
interface Sure {
  get(): number;
  name: string;
}
const st: { get(): number | undefined; name: string } = new Store();
const su = st as Sure;
console.log(su.get() + 1, su.name);
