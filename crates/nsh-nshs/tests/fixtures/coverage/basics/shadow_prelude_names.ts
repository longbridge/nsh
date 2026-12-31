// User declarations named like prelude types do not change what the
// compiler synthesizes (async functions, generators, template literals) or
// what the builtin type names mean elsewhere.
class Error {
  constructor(public m: string) {}
}
class TypeError {
  constructor(public z: number) {}
}
class TemplateStringsArray {
  constructor(public q: number) {}
}
async function f(): Promise<number> {
  return 1;
}
function* g(): Generator<number> {
  yield 1;
  yield 2;
}
async function* ag(): AsyncGenerator<number> {
  yield 5;
}
function tag(s: readonly string[], ...v: number[]): string {
  return s.join("|") + v.length;
}
type Array<T> = { only: T };
type Record<K, V> = { key: K; value: V };
function arrays(): void {
  const a: Array<number> = { only: 3 };
  const r: Record<string, number> = { key: "k", value: 4 };
  console.log(a.only, r.key, r.value);
  // An index signature is still a dictionary.
  const d: { [k: string]: number } = { z: 1 };
  console.log(d["z"]);
}
async function main(): Promise<void> {
  console.log(await f());
  const it = g();
  console.log(it.next().value, [...g()].length);
  for await (const x of ag()) console.log(x);
  console.log(new Error("mine").m, new TypeError(7).z, new TemplateStringsArray(2).q);
  console.log(tag`a${1}b`);
  arrays();
  // `then` unwraps a returned promise (by its declared `Awaited` type).
  const n = await Promise.resolve(10)
    .then((x) => x + 5)
    .then((x) => Promise.resolve(x * 2));
  console.log(n);
}
main();
