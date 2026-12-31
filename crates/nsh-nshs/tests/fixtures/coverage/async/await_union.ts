// `await` of a value of one of several promise types, or a promise or not.
async function f(i: number): Promise<number> { if (i % 2) throw new Error("x" + i); return i; }
async function g(i: number): Promise<void> { throw new Error("y" + i); }
async function s(): Promise<string> { return "s"; }
const seen: string[] = [];
for (const op of [() => f(1), () => g(1), () => f(3), () => f(2)]) {
  try { seen.push(String(await op())); } catch (e) { seen.push(e.message); }
}
console.log(seen.join());
for (const op of [() => f(2), () => s()]) {
  const v = await op();
  console.log(typeof v === "string" ? v.length : v + 1);
}
function maybe(n: number): number | Promise<number> { return n > 1 ? Promise.resolve(n) : n; }
console.log((await maybe(1)) + 1, (await maybe(2)) + 1);
function either(n: number): string | Promise<number> | null { return n > 1 ? Promise.resolve(n) : n === 1 ? "one" : null; }
for (const n of [0, 1, 2]) console.log(await either(n));
