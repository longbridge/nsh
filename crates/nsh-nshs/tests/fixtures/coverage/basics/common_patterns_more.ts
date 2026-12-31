export {};
// builder / fluent, mixed generics
class QB<T extends object> { private fs: ((x: T) => boolean)[] = []; where<K extends keyof T>(k: K, v: T[K]): this { this.fs.push((x) => x[k] === v); return this; } run(xs: T[]): T[] { return xs.filter((x) => this.fs.every((f) => f(x))); } }
console.log(new QB<{ a: number; b: string }>().where("a", 1).where("b", "x").run([{ a: 1, b: "x" }, { a: 1, b: "y" }]));
// result type
type Ok<T> = { ok: true; value: T }; type Err<E> = { ok: false; error: E }; type Res<T, E = Error> = Ok<T> | Err<E>;
const ok = <T>(value: T): Ok<T> => ({ ok: true, value }); const err = <E>(error: E): Err<E> => ({ ok: false, error });
function parse(s: string): Res<number, string> { const n = Number(s); return Number.isNaN(n) ? err("bad " + s) : ok(n); }
for (const r of ["1", "z"].map(parse)) console.log(r.ok ? r.value + 1 : r.error.toUpperCase());
// recursion types
type Tree<T> = { v: T; kids?: Tree<T>[] }; const walk = <T,>(t: Tree<T>, f: (v: T) => void): void => { f(t.v); t.kids?.forEach((k) => walk(k, f)); }; const seen: number[] = []; walk({ v: 1, kids: [{ v: 2 }, { v: 3, kids: [{ v: 4 }] }] }, (v) => seen.push(v)); console.log(seen);
type Json = string | number | boolean | null | Json[] | { [k: string]: Json }; const depth = (j: Json): number => Array.isArray(j) ? 1 + Math.max(0, ...j.map(depth)) : j && typeof j === "object" ? 1 + Math.max(0, ...Object.values(j).map(depth)) : 0; console.log(depth({ a: [1, { b: [] }] }));
// template literal types, satisfies
type Evt = `on${Capitalize<"click" | "key">}`; const hs: Partial<Record<Evt, () => string>> = { onClick: () => "c" }; console.log(hs.onClick?.(), hs.onKey?.());
const conf = { port: 80, host: "h" } satisfies Record<string, string | number>; console.log(conf.port.toFixed(1), conf.host.length);
// enum
enum Dir { Up = 1, Down, Left = "L" } const enum CE { X = 1 << 2, Y = X | 1 } console.log(Dir.Up, Dir[2], CE.Y);
enum Flags { None = 0, A = 1 << 0, B = 1 << 1, AB = A | B } let fl: Flags = Flags.A; fl |= Flags.B; console.log(fl === Flags.AB, Flags[fl]);
// getters in object literals, this in methods
const acc = { _v: 1, get v() { return this._v; }, set v(x) { this._v = x * 2; }, inc() { this.v = this._v + 1; return this; } }; acc.inc().inc(); console.log(acc.v);
// closures in loops & generators delegating
const fsx: (() => number)[] = []; for (let i = 0; i < 3; i++) fsx.push(() => i); console.log(fsx.map((f) => f()));
function* a1() { yield* [1, 2]; return 9; } function* b1() { const r = yield* a1(); yield r; } console.log([...b1()]);
// async iteration + errors
async function* ticks(n: number) { try { for (let i = 0; i < n; i++) { await Promise.resolve(); yield i; } } finally { console.log("cleanup"); } }
(async () => { for await (const t of ticks(5)) { if (t === 2) break; console.log("t", t); } const rs = await Promise.allSettled([Promise.resolve(1), Promise.reject(new Error("x"))]); console.log(rs.map((r) => (r.status === "fulfilled" ? r.value : (r.reason as Error).message))); try { await Promise.all([1, Promise.reject(new TypeError("t"))]); } catch (e) { if (e instanceof TypeError) console.log(e.name, e.message); } })();
// overloads
function pick(x: string): string[]; function pick(x: number): number; function pick(x: string | number): string[] | number { return typeof x === "string" ? x.split("") : x * 2; } console.log(pick("ab").length, pick(4) + 1);
// index access & assertions
const map = new Map<string, { n: number }[]>(); (map.get("a") ?? map.set("a", []).get("a")!).push({ n: 1 }); console.log(map);
const byKey = <T, K extends string>(xs: T[], f: (x: T) => K) => xs.reduce((m, x) => { (m[f(x)] ||= []).push(x); return m; }, {} as Record<K, T[]>); console.log(byKey([1, 2, 3], (n) => (n % 2 ? "odd" : "even")));
const comp = <A, B, C>(f: (b: B) => C, g: (a: A) => B) => (a: A) => f(g(a)); console.log(comp((n: number) => n + 1, (s: string) => s.length)("abc"));
console.log([1, 2, 3, 4].reduce<{ s: number; n: number }>((a, x) => ({ s: a.s + x, n: a.n + 1 }), { s: 0, n: 0 }), Object.entries({ x: 1, y: 2 }).map(([k, v]) => `${k}=${v}`).join("&"));
class Node2<T> { next: Node2<T> | null = null; constructor(public val: T) {} *[Symbol.iterator](): IterableIterator<T> { let c: Node2<T> | null = this; while (c) { yield c.val; c = c.next; } } } const n2 = new Node2(1); n2.next = new Node2(2); console.log([...n2], Math.max(...n2));
interface Plug { name: string; setup?(ctx: { log(s: string): void }): void | (() => void) } const plugs: Plug[] = [{ name: "a", setup(ctx) { ctx.log("in"); return () => ctx.log("out"); } }, { name: "b" }]; const outs = plugs.map((p) => p.setup?.({ log: (s) => console.log(p.name, s) })); outs.forEach((o) => typeof o === "function" && o());
const dt = new Date(2020, 1, 1); console.log(dt.getYear(), new Date(0).toGMTString());
