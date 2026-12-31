export {};
class Money { constructor(public v: number) {} [Symbol.toPrimitive](hint: string): string | number { return hint === "string" ? "$" + this.v : this.v; } }
const mo = new Money(5); console.log(`${mo}`, String(mo));
class Even { static [Symbol.hasInstance](x: unknown) { return typeof x === "number" && x % 2 === 0; } }
console.log((2 as unknown) instanceof Even);
// decorators-free patterns
type Action = { type: "add"; n: number } | { type: "reset" };
const reducers: { [K in Action["type"]]: (s: number, a: Extract<Action, { type: K }>) => number } = { add: (s, a) => s + a.n, reset: () => 0 };
function reduce(s: number, a: Action): number { return (reducers[a.type] as (s: number, a: Action) => number)(s, a); }
console.log(reduce(1, { type: "add", n: 4 }), reduce(3, { type: "reset" }));
const enumLike = { A: "a", B: "b" } as const; type EL = (typeof enumLike)[keyof typeof enumLike];
const isEL = (x: string): x is EL => (Object.values(enumLike) as string[]).includes(x); console.log(isEL("a"), isEL("c"));
label: for (let i = 0; i < 3; i++) { for (let j = 0; j < 3; j++) { if (j === 1) continue label; if (i === 2) break label; console.log(i, j); } }
const { a: { b: deep = 3 } = {}, ...others } = { a: { b: undefined }, c: 1, d: 2 } as { a?: { b?: number }; c: number; d: number }; console.log(deep, others);
let x: number | undefined; x ??= 4; x ||= 5; x &&= 6; console.log(x);
const fnobj = Object.assign((n: number) => n * 2, { label: "dbl" }); console.log(fnobj(2), fnobj.label);
abstract class Sh { abstract get area(): number; describe() { return `${this.constructor.name}:${this.area}`; } } class Ci extends Sh { get area() { return 3; } } console.log(new Ci().describe());
function assertNever(x: never): never { throw new Error("no " + x); } function sw(k: "a" | "b") { switch (k) { case "a": return 1; case "b": return 2; default: return assertNever(k); } } console.log(sw("b"));
const sym = Symbol("s"); const os = { [sym]: 1, ["k1"]: 2 }; console.log(os[sym], os.k1);
const tup = [1, "a", true] as const; const [t1, ...tr] = tup; console.log(t1, tr);
console.log([3, 1, 2].sort((a, b) => b - a), [..."héy"].length, "a-b-c".split("-", 2), "x".padStart(3, "ab"));
var hoisted = typeof later; function later() {} console.log(hoisted);
console.log(((a: number, b = a * 2, ...c: number[]) => a + b + c.length)(1), new Array(3).fill(0).map((_, i) => i));
const gen = (function* () { const r: string = yield 1; console.log("got", r); return 2; })(); console.log(gen.next(), gen.next("in"));
class Cnt { #c = 0; get c() { return this.#c; } set c(v) { this.#c = v; } static { console.log("static"); } inc = () => ++this.c; } const { inc } = new Cnt(); inc(); console.log(inc());
type DeepRO<T> = { readonly [K in keyof T]: T[K] extends object ? DeepRO<T[K]> : T[K] }; const ro: DeepRO<{ a: { b: number } }> = { a: { b: 1 } }; console.log(ro.a.b);
try { null!.foo; } catch (e) { console.log((e as Error).constructor.name); }
