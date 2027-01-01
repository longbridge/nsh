class Other {
  get key(): string {
    return "k";
  }
}
interface Context<T> {
  (): T;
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
const c = context(5);
console.log(new Other().key, c(), typeof c.key, c.Provider({ value: 1, children: "x" }));
