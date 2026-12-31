// A function cast to one with fewer parameters.
class Store {
  getItem(key?: string): Promise<unknown> {
    return Promise.resolve("item " + key);
  }
  two(a: number, b: number): string {
    return a + ":" + b;
  }
}
const o = new Store();
console.log(await (o.getItem as () => Promise<unknown>)());
const lib = {
  getItem: async (key: string): Promise<unknown> => "lib " + key,
  sum(a: number, b: number) {
    return `${a}/${b}`;
  },
};
console.log(await (lib.getItem as () => Promise<unknown>)());
function f(a: string, b?: number): string {
  return a + b;
}
console.log((f as (a: string) => string)("q"));
console.log((o.two as unknown as (a: number) => string)(1));
const g = lib.sum as unknown as () => string;
console.log(g());
export {};
