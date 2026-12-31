// call, apply and bind of functions, methods and functions with a `this` parameter.
function deb(fn: (...a: any[]) => void) { let n = 0; return function (this: any, ...args: any[]) { n++; fn.apply(this, args); return n; }; }
const d = deb((x) => console.log("d", x)); console.log(d(1), d.call({}, 2));
const who = function (this: { n: number }, k: number) { return this.n + k; }; console.log(who.call({ n: 5 }, 1), who.bind({ n: 7 }, 3)());
const logged = deb(function (this: { id: number }, x: number) { console.log(this.id, x); }); logged.call({ id: 42 }, 8);
function outer() { function inner(this: any, a: number) { return [this, a]; } return [inner.call("s", 1), inner(2)]; } console.log(outer());
class Btn { n = 1; onClick() { this.n++; return this.n; } hook() { return this.onClick.bind(this); } all() { return this.onClick.call(this) + this.onClick.apply(this); } }
const b = new Btn(); const k = b.hook(); k(); console.log(k(), b.all(), b.n);
const c2 = new Btn(); c2.n = 100; console.log(b.onClick.call(c2), b.onClick.bind(c2)(), b.n);
const anyf: any = (a: number, z: number) => a - z; console.log(anyf.call(null, 5, 2), anyf.apply(null, [9, 1]), anyf.bind(null, 10)(4));
const nums = [4, 9, 2]; console.log(Math.max.apply(null, nums), Math.max.call(null, 1, 7)); const all: number[] = [1]; all.push.apply(all, nums); console.log(all);
function id<T>(x: T): T { return x; } console.log(id.call(null, "g")); function first<T>(this: T[], i: number): T { return this[i]; } console.log(first.call(["a", "b"], 1));
console.log(Array.prototype.slice.call(nums, 1), [].concat.call([1], [2]), String.prototype.toUpperCase.call("x"));
const opt = (a: number, b = 10, ...r: string[]) => a + b + r.join(); console.log(opt.bind(null, 1)(), opt.bind(null, 1, 2)("q", "w"), opt.bind(null, 1, 2, "z")("y"), opt.call(null, 3));
let evals = 0; const get = () => { evals++; return (x: number) => x; }; const bb = get().bind(null, 6); bb(); bb(); console.log(evals, bb());
type Callable = { call(x: number): string }; const own: Callable = { call: (x) => "own" + x }; console.log(own.call(4));
console.log({}.toString.call([]), ({}).hasOwnProperty.call({ a: 1 }, "a"), "".trim.call("  z "));
