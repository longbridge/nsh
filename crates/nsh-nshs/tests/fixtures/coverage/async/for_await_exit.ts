async function* g() { try { yield 1; yield 2; } finally { await Promise.resolve(0); console.log("fin"); } }
for await (const x of g()) { console.log(x); break; }
console.log("after");
class S1 { [Symbol.asyncIterator](): AsyncIterableIterator<number> { let i = 0; const it = { next: async (): Promise<IteratorResult<number, undefined>> => i < 2 ? { value: i++, done: false } : { value: undefined, done: true }, return: async (): Promise<IteratorResult<number, undefined>> => { console.log("ret"); return { value: undefined, done: true }; }, [Symbol.asyncIterator]() { return it as any; } }; return it as any; } }
for await (const x of new S1()) { console.log(x); break; }
async function f() { for await (const x of g()) { return x; } return 0; }
console.log(await f());
try { for await (const x of g()) { throw new Error("t"); } } catch (e) { console.log(e.message); }
