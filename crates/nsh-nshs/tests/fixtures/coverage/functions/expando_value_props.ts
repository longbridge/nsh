interface Accessor<T> { (): T }
interface Sig<T> extends Accessor<T> { set(v: T): void }
interface Context<T> extends Accessor<T> {
  key: object;
  Provider: (props: { value: T; children?: string }) => string;
}
function context<T>(defaultValue: T): Context<T> {
  const key = {};
  const read = (): T => defaultValue;
  read.key = key;
  read.Provider = (props: { value: T; children?: string }): string => props.children ?? "";
  return read;
}
function sig<T>(v: T): Sig<T> {
  let cur = v;
  const f = (): T => cur;
  f.set = (x: T): void => { cur = x; };
  return f;
}
const c = context(sig<"a" | "b">("a"));
console.log(c()(), c.Provider({ value: sig<"a" | "b">("b"), children: "kids" }));
const d = context(3);
console.log(d());
