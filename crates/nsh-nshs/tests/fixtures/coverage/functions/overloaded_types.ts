// Function types of several call signatures, and overloads with rest parameters.
type G = { (a: number): string; (a: string): number };
const g: G = ((a: any) => typeof a === "number" ? "n" : 1) as G; console.log(g(1), g("s"));
interface L { on(e: "a", f: (n: number) => void): void; on(e: string, ...r: any[]): void }
class Q implements L { on(e: string, ...r: any[]): void { console.log(e, r.length); } } const q: L = new Q(); q.on("a", (n) => { }); q.on("z", 1, 2);
interface Pick2 { (sel: string): string; (n: number, m: number): number; readonly tag?: string }
interface Fmt { (n: number): string; (s: string, up: boolean): string }
function impl(n: number): string; function impl(s: string, up: boolean): string; function impl(x: any, up?: boolean): string { return typeof x === "number" ? "#" + x : up ? x.toUpperCase() : x; }
const ff: Fmt = impl; console.log(ff(3), ff("ab", true));
function use(g: Fmt) { return [1, 2].map((n) => g(n)).join() + g("z", false); } console.log(use(ff), use(impl));
class Em { private hs: Record<string, ((...a: any[]) => void)[]> = {}; on(e: "n", h: (n: number) => void): this; on(e: string, h: (...a: any[]) => void): this; on(e: string, h: (...a: any[]) => void): this { (this.hs[e] ??= []).push(h); return this; } emit(e: string, ...a: any[]) { for (const h of this.hs[e] ?? []) h(...a); } }
interface IEm { on(e: "n", h: (n: number) => void): IEm; on(e: string, h: (...a: any[]) => void): IEm; emit(e: "n", n: number): void; emit(e: string, ...a: any[]): void }
const em: IEm = new Em(); em.on("n", (n) => console.log(n + 1)).on("q", (a, b) => console.log(a, b)); em.emit("n", 1); em.emit("q", 1, "x"); em.emit("q", ...[5, 6]);
type C2 = { (a: number): number; (a: string): string }; const id: C2 = (a: any) => a; const r1: number = id(1); const r2: string = id("s"); console.log(r1, r2);
