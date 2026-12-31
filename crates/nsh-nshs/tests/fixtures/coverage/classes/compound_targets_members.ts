// As compound_targets.ts, for members of classes, namespaces, maps, ...
// classes, namespaces, closures, private and nested targets
namespace N { export class C { static c = 1; } export let v = 1; export const o = { a: 1 }; }
N.C.c += 1; N.C.c++; N.v += 2; N.v++; N.o.a += 5; N.o.a--; console.log(N.C.c, N.v, N.o.a);
class P { #x = 1; static #s = 2; arr = [1, 2, 3]; nested = { p: { q: 1 } };
  bump(): number { this.#x += 2; this.#x++; P.#s *= 3; this.arr[this.#x - 3]++; this.arr[this.idx()] += 5; this.nested.p.q += 1; return this.#x + P.#s; }
  idx(): number { return 0; }
  static make(): P { made++; return new P(); } }
let made = 0;
const p = new P(); console.log(p.bump(), p.arr.join(), p.nested.p.q);
const ps = [new P(), new P()]; let i = 0;
ps[i++].nested.p.q += 4; ps[i].arr[1] *= 3; ps[i + 0].arr[i + 1] -= 1; console.log(i, ps[0].nested.p.q, ps[1].arr.join());
P.make().arr[0] += 1; P.make().nested.p.q++; console.log(made);
const old = ps[1].arr[0]++; const nw = ++ps[1].arr[0]; console.log(old, nw);
const m = new Map<string, { n: number }>([["a", { n: 1 }]]); m.get("a")!.n += 6; m.get("a")!.n++; console.log(m.get("a")!.n);
const str: { s: string } = { s: "a" }; function gs() { made += 10; return str; } gs().s += "b"; gs().s += 1; console.log(str.s, made);
const grid = [[1, 2], [3, 4]]; let r = 0; grid[r++][r] += 10; grid[r][--r] ||= 7; console.log(JSON.stringify(grid), r);
const u8 = new Uint8Array(3); let w = 0; u8[w++] += 300; u8[w++] |= 5; u8[w++]--; console.log(u8.join(), w);
const opt: { c?: number } = {}; function go() { made++; return opt; } go().c ??= 3; go().c ??= 4; go().c = 5; console.log(opt.c, made);
async function af(): Promise<void> { const o = { n: 1 }; const f = async () => o; (await f()).n += 2; (await f()).n++; o.n += await Promise.resolve(5); console.log(o.n); }
af();
function* gen(): Generator<number, string, any> { const o = [0, 0]; const k: number = yield 1; o[k] += 5; o[k + 1]++; return o.join(); }
const it = gen(); it.next(); it.next(1); console.log(it.next(0).value);
