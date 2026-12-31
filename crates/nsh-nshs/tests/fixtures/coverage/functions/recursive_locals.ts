// Functions in functions that call each other.
export {};
function q(k: number) {
  async function a(n: number): Promise<number> {
    return n ? await b(n - 1) : 0;
  }
  async function b(n: number) {
    let s = 0;
    for (let i = 0; i < n; i++) s += await a(0);
    return s + k + (n ? await a(n - 1) : 1);
  }
  function* c(n: number): Generator<number> {
    yield n;
    if (n) yield* d(n - 1);
  }
  function* d(n: number): Generator<number> {
    yield n * 10;
    if (n) yield* c(n - 1);
  }
  const e = () => f("x") + f(2);
  function f(x: string): string;
  function f(x: number): string;
  function f(x: any): any {
    return typeof x === "string" && !isN(x) ? x + x : x > 5 ? e() : "n";
  }
  function isN(x: unknown): x is number {
    return typeof x === "number" && !!f;
  }
  function g(v: unknown) {
    return h(v) ? v.length : -1;
  }
  function h(v: unknown): v is string {
    return typeof v === "string" || v === 1 && g("a") > 9;
  }
  a(4).then((v) => console.log("a", v));
  console.log([...c(3)], e(), g("abc"), g(1));
}
q(1);
q(2);
{
  const h = async (d: number): Promise<number> => d ? 1 : Promise.resolve(2);
  console.log(await h(0), await h(1));
  const m = async (d: number) => {
    if (d) return 1;
    return Promise.resolve(2);
  };
  console.log(await m(0) + 1, await m(1));
}
