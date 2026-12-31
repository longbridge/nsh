const o = { n: 1, inc() { this.n++; return this.n; } };
console.log(o.inc());
console.log(o.inc(), o.n);
interface Counter { count: number; add(k: number): number; twice(): number }
const c: Counter = {
  count: 0,
  add(k: number) { this.count += k; return this.count; },
  twice() { return this.add(1) + this.add(1); },
};
console.log(c.twice(), c.count);
const p = {
  name: "p",
  greet() { return "hi " + this.name; },
  later() { const f = () => this.greet(); return f(); },
  both() { return this.greet().length + this.size(); },
  size(): number { return this.name.length; },
};
console.log(p.later(), p.both());
function make(x: number) {
  return { x, get2() { return this.x * 2; } };
}
console.log(make(21).get2());

const g = { a: 2, get double() { return this.a * 2; } };
console.log(g.double);
g.a = 5;
console.log(g.double);
const t = {
  _c: 0,
  get celsius(): number { return this._c; },
  set celsius(v) { this._c = v; },
  get fahrenheit() { return this.celsius * 9 / 5 + 32; },
};
t.celsius = 100;
console.log(t.fahrenheit, t.celsius);
t.celsius += 10;
console.log(t.celsius);
