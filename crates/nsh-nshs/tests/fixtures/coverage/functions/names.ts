// The names and lengths of functions.
const g = () => {};
console.log(g.name, (() => {}).name === "", g.length);
const o = {
  a: () => 1,
  b() {
    return 2;
  },
  c: function () {},
  d: function dd() {},
  get e() {
    return 1;
  },
};
console.log(o.a.name, o.b.name, o.c.name, o.d.name);
function named(a: number, b: string) {}
console.log(named.name, named.length);
const cb: () => void = named as any;
const h: () => void = g;
console.log(h.name);
class K {
  m() {}
  static s() {}
  f = () => {};
}
console.log(K.name, new K().m.name, K.s.name, new K().f.name);
let later;
later = () => 1;
console.log(later.name);
function p(x = () => 1) {
  console.log(x.name);
}
p();
const { q = () => {} } = {} as { q?: () => void };
console.log(q.name);
function show(fn: Function) {
  return fn.name;
}
console.log(show(g), show(named));
const n: string = g.name;
console.log(n.length);
console.log(g, named, K, o.b);
