export {};
{
const acc = { _v: 1, inc() { this._v++; return this; } }; acc.inc().inc(); console.log(acc._v);
const acc2 = { _v: 1, get v() { return this._v; }, inc() { this._v++; return this; } }; acc2.inc().inc(); console.log(acc2.v);
function make(n: number) { return { n, add(k: number) { this.n += k; return this; }, twice() { return this.add(this.n); } }; } 
const mk2 = make(2).add(1).twice(); console.log(mk2, mk2.n);
const chain = { items: [] as string[], push(s: string) { this.items.push(s); return this; }, get size() { return this.items.length; }, toString() { return this.items.join("|"); } }; console.log(chain.push("a").push("b").size, `${chain}`, Object.keys(chain));
}
