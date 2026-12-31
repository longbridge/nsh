async function* g(): AsyncGenerator<number, string, string> { let i = 0; try { while (true) { const s = yield i++; console.log("sent", s); } } catch (e) { console.log("caught", e.message); yield -1; } finally { await 0; console.log("fin"); } return "end"; }
const a = g();
console.log(await a.next("0"), await a.next("x"), await a.return("r"), await a.next("y"));
const b = g(); console.log(await b.next("0"), await b.throw(new Error("boom")), await b.next("z"), await b.next("w"));
const c = g(); console.log(await c.return("early"), await c.next("n"));
const d = g(); try { await d.throw(new Error("first")); } catch (e) { console.log("rej", e.message); }
console.log(await d.next("q"));
outer: for (const k of [1, 2]) { inner: for await (const v of g2()) { if (v === 1) continue inner; if (v === 2) continue outer; } }
async function* g2(): AsyncGenerator<number> { try { yield 1; yield 2; yield 3; } finally { console.log("g2 fin"); } }
class It implements Iterator<number> { i = 0; next(): IteratorResult<number, undefined> { return this.i < 3 ? { value: this.i++, done: false } : { value: undefined, done: true }; } return(): IteratorResult<number, undefined> { console.log("return called"); return { value: undefined, done: true }; } }
class Its { [Symbol.iterator](): It { return new It(); } }
for (const x of new Its()) { if (x === 1) break; console.log(x); }
for (const x of new Its()) console.log(x);
const [p0] = new Its(); console.log(p0);
