// `any` as a promise, or as a union with one: of any type argument, its value checked.
async function run(f: (p: number) => string | Promise<any>): Promise<string> { try { return await f(1); } catch (e) { return "E " + e.message; } }
async function main() {
  console.log(await run((p) => "a" + p));
  console.log(await run(async (p) => "b" + p));
  console.log(await run((async (p: number) => { await null; return `c${p}`; }) as any));
  console.log(await run((async () => { throw new Error("d"); }) as any));
  console.log(await run((() => { throw new Error("e"); }) as any));
}
main();
const g: any = async () => { throw new Error("z"); };
try { const p = g() as Promise<string>; p.catch((e) => console.log("never as string", e.message)); } catch (e) { console.log(e.message); }
type Maybe = Promise<number> | undefined;
const values: any[] = [undefined, Promise.resolve(4), Promise.resolve("no"), 5];
for (const v of values) {
  try { const p = v as Maybe; if (p === undefined) console.log("none"); else p.then((n) => console.log(n + 1), (e) => console.log(e.message)); } catch (e) { console.log(e.message); }
}
const same = Promise.resolve(1);
const back = (same as any) as number | Promise<number>;
console.log(back === same);
const v0: any = Promise.resolve("no");
const p = v0 as Promise<number>;
p.then((n) => console.log(n + 1), (e) => console.log("rejected", e.message));
const q = v0 as Promise<number> | undefined;
if (q !== undefined) q.then((n) => console.log(n + 1), (e) => console.log("rejected q", e.message));
const w = v0 as Promise<number> | number;
if (typeof w !== "number") w.then((n) => console.log(n + 1), (e) => console.log("rejected w", e.message));
