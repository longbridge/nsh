// Awaiting objects with a method `then` that are no promises.
const t = { then(ok: (n: number) => void) { ok(7); } }; console.log((await t) + 1);
class Q implements PromiseLike<number> { constructor(readonly n: number) {} then<A = number, B = never>(f?: ((v: number) => A | PromiseLike<A>) | null, _r?: ((e: unknown) => B | PromiseLike<B>) | null): PromiseLike<A | B> { return Promise.resolve(this.n).then(f) as any; } }
console.log(await new Q(3));
class Bad { then(_ok: (s: string) => void, fail: (e: Error) => void) { fail(new Error("no")); } }
async function f() { try { return await new Bad(); } catch (e) { return (e as Error).message; } } console.log(await f());
const plain = { then: 5 }; console.log(await plain);
