// Promises found in values of unknown types.
async function f(x: unknown) {
  if (x instanceof Promise) {
    const v = await x;
    console.log("p", v);
    return x.then((q) => q);
  }
  return x;
}
f(Promise.resolve(3)).then(console.log);
f(4).then((v) => console.log(v));
const x: unknown = Promise.resolve("s");
const p = x as Promise<unknown>;
p.then((v) => console.log("cast", v));
const y = x as Promise<string>;
y.then((v) => console.log(v.length));
interface Fo {
  f: () => void;
  g?: (x: number) => void;
}
const src: any = { f() {}, g: (x: number) => {} };
const fo: Fo = src;
console.log(fo.f === fo.f, fo.g === fo.g);
const st = { f: () => 1, g: () => true };
const sf: Fo = st;
console.log(sf.f === sf.f, sf.g === sf.g);
type L = ((s: "a") => void) | ((n: number, m: number) => void);
function on(l: L) {
  const a = l as (n: number, m: number) => void;
  a(1, 2);
}
on((n: number, m: number) => console.log(n + m));
function is(v: unknown): v is Promise<string> {
  return v instanceof Promise;
}
if (is(x)) x.then((n) => console.log(typeof n));
