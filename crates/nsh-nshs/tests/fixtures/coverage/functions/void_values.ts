// The result of a void call as a value: undefined.
function f(): void {}
const r = f();
if (r !== undefined) console.log("no");
else console.log("undef");
console.log(`${r}`, `${f()}`, r === undefined, String(r), typeof r);
const g = (): void => {};
const v = g();
console.log(v, [v], [g(), g()], { v });
let w = f();
w = g();
console.log(w);
const h: () => void = () => {};
const q = h();
console.log(typeof q);
const xs = [1, 2].map((x) => f());
console.log(xs, xs.length);
function run<T>(cb: () => T): T {
  return cb();
}
const z = run(f);
console.log(z, z === undefined);
async function af(): Promise<void> {}
const aw = await af();
console.log(aw, `${aw}`);
const t = true ? f() : undefined;
console.log(t);
const u: unknown = f();
console.log(u);
const m = new Map<string, void>();
m.set("a", f());
console.log(m.get("a"), m.size);
console.log(f() ?? "dflt");
const cond = Math.random() > 2 ? f() : 3;
console.log(cond);
function vv(x: void | number) {
  return x === undefined ? "u" : x;
}
console.log(vv(f()), vv(3));
