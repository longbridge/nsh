// Resolving a method's overloads may instantiate a generic class; the
// overloads stay with that method, not with the instance's methods.
class Reader<T> {
  constructor(private value: T) {}
  read(): T {
    return this.value;
  }
}
class Source<T> {
  constructor(private value: T) {}
  getReader(opts: { mode: "text" }): string;
  getReader(): Reader<T>;
  getReader(...args: unknown[]): unknown {
    return args.length === 0 ? new Reader(this.value) : "text";
  }
}
const s = new Source<number>(7);
const r = s.getReader();
console.log(r.read(), s.getReader({ mode: "text" }));
