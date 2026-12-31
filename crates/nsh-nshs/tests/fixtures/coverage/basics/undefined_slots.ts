// Every slot may hold `undefined`, as in JavaScript: missing entries,
// reads out of range, `x!`, `let x!: T`, writes past the end (holes).
const m: Record<string, number> = { a: 1 };
const z = m.nope;
console.log(z, typeof z, z === undefined, z + 1);
const flags: Record<string, boolean> = {};
const f = flags.x;
console.log(f, typeof f, f ? "t" : "f", f === undefined, !f);
const xs = [1, 2];
const y = xs[5];
console.log(y, y === undefined, String(y), `${y}`, [y].join("-"));
const strs = ["a"];
const s = strs[3];
console.log(s, s === undefined, s ?? "dflt");
try { console.log(s.length); } catch (e) { console.log((e as Error).message); }
let late!: string;
console.log(late);
function g(): number { return h(); }
function h(): number { return 3; }
console.log(g());
class C { v: string | null = "x"; reset() { this.v = null; } }
const c = new C();
if (c.v !== null) { c.reset(); console.log(c.v); }
type K = "a" | "b";
function sw(k: K): number { switch (k) { case "a": return 1; case "b": return 2; } }
console.log(sw(("c" as string) as K));
const n = xs.pop()!;
const e: number[] = [];
console.log(e.pop()!, n);
const arr: number[][] = [];
arr[3] = [1];
console.log(arr.length, arr[0], arr[3]);
const obj = { a: 1 } as { a: number; b: number };
console.log(obj.b);
const fns: Record<string, () => number> = {};
const fx = fns.x;
try { fx(); } catch (e) { console.log((e as Error).message); }
const byLine2: number[][] = [];
byLine2[2] ??= [];
byLine2[2].push(5);
for (let i = 0; i < byLine2.length; i++) {
  const here = byLine2[i];
  if (!here) { console.log(i, "none"); continue; }
  console.log(i, here.join(","));
}
const ns: number[] = [1];
ns[3] = 4;
console.log(ns.length, ns.join(","), ns[1], ns[1] === undefined);
const bs: boolean[] = [];
bs[1] = true;
console.log(bs.length, bs[0], bs.join(","));
for (const x of ns) console.log(x);
console.log(JSON.stringify(ns), JSON.stringify(bs));
