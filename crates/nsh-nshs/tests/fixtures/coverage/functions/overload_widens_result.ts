interface Signal<T> { (): T; set(v: T): void; update(f: (v: T) => T): void; }
interface ViewRef { focus(): void; blur(): void }
export function signal<T>(): Signal<T | undefined>;
export function signal<T>(v: T, options?: { a: number }): Signal<T>;
export function signal<T>(given?: T, options?: { a: number }): Signal<T> {
  const cell = { value: given as T };
  const f = (): T => cell.value;
  f.set = (v: T): void => { cell.value = v; };
  f.update = (g: (v: T) => T): void => { cell.value = g(cell.value); };
  return f;
}
const a = signal<ViewRef>();
console.log(a() === undefined);
interface Num { id: number }
const b = signal<Num>(); console.log(b() === undefined);
const c = signal<string>(); console.log(c());
