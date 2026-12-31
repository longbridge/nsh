export {};
{
type Events = { open: [id: number]; close: []; msg: [string, { at: number }] };
class Emitter<E extends Record<string, unknown[]>> { private m: { [K in keyof E]?: Array<(...a: E[K]) => void> } = {}; on<K extends keyof E>(k: K, f: (...a: E[K]) => void): () => void { (this.m[k] ??= []).push(f); return () => { this.m[k] = this.m[k]?.filter((g) => g !== f); }; } emit<K extends keyof E>(k: K, ...a: E[K]): void { this.m[k]?.forEach((f) => f(...a)); } }
const em = new Emitter<Events>(); const off = em.on("open", (id) => console.log("open", id + 1)); em.on("msg", (s, { at }) => console.log(s, at)); em.on("close", () => console.log("closed")); em.emit("open", 1); off(); em.emit("open", 2); em.emit("msg", "hi", { at: 3 }); em.emit("close");
}
{
function memo<A extends unknown[], R>(f: (...a: A) => R, key: (...a: A) => string = (...a) => JSON.stringify(a)): (...a: A) => R { const c = new Map<string, R>(); return (...a) => { const k = key(...a); if (c.has(k)) return c.get(k)!; const v = f(...a); c.set(k, v); return v; }; }
let n = 0; const add = memo((a: number, b: number) => { n++; return a + b; }); console.log(add(1, 2), add(1, 2), n);
function debounce<F extends (...args: any[]) => void>(fn: F, ms: number) { let t: ReturnType<typeof setTimeout> | undefined; return (...args: Parameters<F>) => { clearTimeout(t); t = setTimeout(() => fn(...args), ms); }; }
const d = debounce((s: string, k: number) => console.log("ran", s, k), 60);
class LRU<K, V> { #m = new Map<K, V>(); constructor(readonly max: number) {} get(k: K): V | undefined { const v = this.#m.get(k); if (v !== undefined) { this.#m.delete(k); this.#m.set(k, v); } return v; } set(k: K, v: V): this { this.#m.delete(k); this.#m.set(k, v); if (this.#m.size > this.max) this.#m.delete(this.#m.keys().next().value!); return this; } get keys(): K[] { return [...this.#m.keys()]; } }
const l = new LRU<string, number>(2).set("a", 1).set("b", 2); l.get("a"); l.set("c", 3); console.log(l.keys);
}
{
class HttpError extends Error { constructor(readonly status: number, message?: string, options?: ErrorOptions) { super(message ?? `HTTP ${status}`, options); this.name = "HttpError"; } get retry() { return this.status >= 500; } static is(e: unknown): e is HttpError { return e instanceof HttpError; } }
async function retry<T>(f: (n: number) => Promise<T>, times = 3): Promise<T> { let last: unknown; for (let i = 0; i < times; i++) { try { return await f(i); } catch (e) { last = e; if (HttpError.is(e) && !e.retry) throw e; } } throw new Error("gave up", { cause: last }); }
(async () => { console.log(await retry(async (n) => { if (n < 2) throw new HttpError(503); return "ok" + n; })); try { await retry(async () => { throw new HttpError(404, "nope"); }); } catch (e) { console.log(String(e), e instanceof HttpError && e.status); } try { await retry(() => Promise.reject(new HttpError(500)), 1); } catch (e) { const c = (e as Error).cause; console.log((e as Error).message, c instanceof Error ? c.message : c); }
const { promise, resolve } = Promise.withResolvers<number>(); setTimeout(() => resolve(4), 1); console.log(await promise); const rs = await Promise.race([new Promise<string>((r) => setTimeout(r, 5, "slow")), Promise.resolve("fast")]); console.log(rs); const any = await Promise.any([Promise.reject(new Error("a")), 3]); console.log(any); try { await Promise.any([Promise.reject(new Error("z"))]); } catch (e) { if (e instanceof AggregateError) console.log(e.errors.length, e.name); } })();
}
{
type State = { status: "idle" } | { status: "loading"; since: number } | { status: "done"; data: string[] } | { status: "error"; error: Error };
type Act = { type: "load" } | { type: "ok"; data: string[] } | { type: "fail"; error: Error };
const reducer = (s: State, a: Act): State => { switch (a.type) { case "load": return { status: "loading", since: 1 }; case "ok": return s.status === "loading" ? { status: "done", data: [...a.data] } : s; case "fail": return { ...s, status: "error", error: a.error }; } };
let s: State = { status: "idle" }; for (const a of [{ type: "ok", data: ["x"] }, { type: "load" }, { type: "ok", data: ["a", "b"] }, { type: "fail", error: new Error("e") }] as Act[]) { s = reducer(s, a); console.log(s.status, s.status === "done" ? s.data.length : "-"); }
const view: Record<State["status"], (s: any) => string> = { idle: () => "i", loading: (s) => `l${s.since}`, done: (s) => s.data.join(), error: (s) => s.error.message }; console.log(view[s.status](s));
type Paths<T> = T extends object ? { [K in keyof T & string]: T[K] extends object ? K | `${K}.${Paths<T[K]>}` : K }[keyof T & string] : never; const get = <T extends object>(o: T, p: string): unknown => p.split(".").reduce<any>((x, k) => x?.[k], o); console.log(get({ a: { b: { c: 5 } } }, "a.b.c"), get({ a: 1 }, "z.y"));
function assertIsString(v: unknown): asserts v is string { if (typeof v !== "string") throw new TypeError("not string"); } const v: unknown = "str"; assertIsString(v); console.log(v.toUpperCase());
}
{
const re = /(?<y>\d{4})-(?<m>\d\d)/gu; const txt = "on 2024-05 and 2023-11"; for (const m of txt.matchAll(re)) console.log(m.index, m.groups?.y, m.groups!.m); console.log(txt.replace(re, (_, y, m) => `${m}/${y}`), txt.replace(re, "$<m>.$<y>"), txt.split(/\s+/)); const [, yy] = /(\d+)/.exec("ab12") ?? []; console.log(yy);
const html = (s: TemplateStringsArray, ...v: unknown[]) => s.raw.reduce((a, x, i) => a + x + (i < v.length ? `<${v[i]}>` : ""), ""); console.log(html`a ${1} b ${"q"} \n`, String.raw`\d${1}`);
const users = [{ n: "z", a: 3, t: ["x"] }, { n: "a", a: 3, t: ["y", "x"] }, { n: "b", a: 1, t: [] as string[] }]; console.log(users.toSorted((p, q) => q.a - p.a || p.n.localeCompare(q.n)).map((u) => u.n).join(), users.flatMap((u) => u.t), [...new Set(users.flatMap((u) => u.t))].sort(), users.findLast((u) => u.a === 3)?.n, users.at(-1)?.n, Object.groupBy(users, (u) => (u.a > 2 ? "hi" : "lo")).hi?.length, users.some((u) => !u.t.length), Math.max(...users.map((u) => u.a)));
const { n: first, ...restU } = users[0]; console.log(first, restU); const sum = users.reduce((s, { a }) => s + a, 0); console.log(sum, (sum / 3).toFixed(2), (1234567.891).toLocaleString("en-US"), parseInt("12px"), Number.parseFloat("1.5e3"), (255).toString(16), 0.1 + 0.2);
const o: { [k: string]: number } = { b: 1, a: 2 }; for (const k in o) console.log(k, o[k]); delete o.b; console.log("b" in o, Object.hasOwn(o, "a"), Object.fromEntries(Object.entries(o).map(([k, v]) => [k + k, v * 2]))); let i = 0; do { i++; if (i === 2) continue; } while (i < 4); console.log(i, i++ + ++i, -7 % 3, 2 ** 10, 7 >>> 1, ~5, 1 / 0, [10, 9, 1].sort());
}
{
interface Repo<T extends { id: string }> { all(): T[]; byId(id: string): T | undefined; save(x: Omit<T, "id"> & Partial<Pick<T, "id">>): T } let seq = 0; function memRepo<T extends { id: string }>(): Repo<T> { const m = new Map<string, T>(); return { all: () => [...m.values()], byId: (id) => m.get(id), save(x) { const id = x.id ?? `id${++seq}`; const full = { ...x, id } as T; m.set(id, full); return full; } }; }
interface Todo { id: string; text: string; done?: boolean; tags: readonly string[] } const todos = memRepo<Todo>(); const t1 = todos.save({ text: "a", tags: ["x"] }); todos.save({ ...t1, text: "a2" }); todos.save({ text: "b", tags: [] }); console.log(todos.all(), todos.byId("id1")?.done, todos.byId("zz")?.text ?? "none");
const update = <T, K extends keyof T>(o: T, k: K, v: T[K]): T => ({ ...o, [k]: v }); console.log(update(t1, "text", "zz").text); const pick = <T extends object, K extends keyof T>(o: T, ...ks: K[]): Pick<T, K> => Object.fromEntries(ks.map((k) => [k, o[k]])) as Pick<T, K>; console.log(pick(t1, "text", "tags")); type Nullable<T> = { [K in keyof T]: T[K] | null }; const nt: Nullable<Todo> = { id: null, text: "t", tags: null }; console.log(nt.id ?? "nil", nt.tags?.length);
const merge = <A extends object, B extends object>(a: A, b: B): A & B => Object.assign({}, a, b); const mg = merge({ a: 1 }, { b: "x" }); console.log(mg.a + 1, mg.b.length, mg); const enumKeys = Object.keys({ a: 1, b: 2 }) as Array<"a" | "b">; for (const k of enumKeys) console.log(k); const fnMap = new Map<string, (x: number) => number>([["dbl", (x) => x * 2], ["neg", (x) => -x]]); console.log([...fnMap].map(([k, f]) => k + f(3)));
}
