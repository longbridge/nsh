// A Promise<unknown> as a Promise<any> and back is the same promise.
async function load(): Promise<unknown> {
  return { n: 1, s: "x" };
}
const p: Promise<unknown> = load();
const q = p as Promise<any>;
const v = await q;
console.log(v.n + 1, v.s);
const r = (await (p as Promise<{ n: number }>)).n;
console.log(r);
q.then((x) => console.log(x.s));
await q;
const same: Promise<unknown> = q;
console.log(same === p);
const back = q as Promise<unknown>;
console.log(await back);
const num = Promise.resolve(3) as Promise<unknown> as Promise<any>;
console.log((await num) + 1);
const xs = [1, 2] as unknown[] as any[];
console.log(xs[0] + 1);
const st = new Set<unknown>([1]) as Set<any>;
for (const x of st) console.log(x + 1);
const mp = new Map<string, unknown>([["a", 1]]) as Map<string, any>;
console.log(mp.get("a") + 1);
class Box<T> {
  constructor(public v: T) {}
  get(): T {
    return this.v;
  }
}
const b = new Box<unknown>({ z: 5 }) as Box<any>;
console.log(b.get().z, b.v.z);
async function identities() {
  const s = new Set<unknown>([1]);
  const t = s as Set<any>;
  console.log(t === s);
  class Cell<T> {
    constructor(public v: T) {}
    get(): T {
      return this.v;
    }
  }
  const b = new Cell<unknown>(1);
  const c = b as Cell<any>;
  console.log(b === c);
  const p: Promise<unknown> = Promise.resolve(1);
  const q = p as Promise<any>;
  console.log(p === q);
  const w: Promise<unknown> = q;
  console.log(w === q);
}
await identities();
