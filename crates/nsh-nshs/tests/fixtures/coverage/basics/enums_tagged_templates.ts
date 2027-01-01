enum E { A, B }
console.log(E[0], E.B, E[E.B], E["A"]);
enum F { X = 1, Y = 3, Z = 3 }
console.log(F[1], F[3]);
try {
  console.log(F[2]);
} catch (e) {
  console.log(e instanceof TypeError);
}
const n: number = 1;
const s: string = E[n];
console.log(s, typeof F[1]);

function tag(s: TemplateStringsArray, ...v: number[]): string { return s.join("|") + v.join(","); }
console.log(tag`a${1}b${2}c`, String.raw`x\ny`);
const html = (strs: TemplateStringsArray, ...vals: string[]) =>
  strs.reduce((acc, s, i) => acc + s + (i < vals.length ? vals[i].toUpperCase() : ""), "");
const who = "world";
console.log(html`hello ${who}!`, tag``, String.raw`\t${who}A`);

function make(k: number) {
  class K { get(): number { return k; } }
  return new K();
}
console.log(make(3).get(), make(4).get());
function counter(start: number, step: number) {
  const label = "c";
  class Counter {
    n = start;
    next(): number { this.n += step; return this.n; }
    name(): string { const f = () => label + this.n; return f(); }
  }
  class Twice extends Counter {
    next(): number { super.next(); return super.next(); }
  }
  const t: Counter = new Twice();
  return [new Counter(), t];
}
const [a, b] = counter(10, 5);
console.log(a.next(), a.next(), b.next(), a.name(), b.name());

function outer(p: string) {
  const mk = (n: number) => {
    class P { s = p + n; show(): string { return this.s + p; } again(): P { return new P(); } }
    return new P();
  };
  return mk(1).again().show();
}
console.log(outer("z"));

function mkRefl(k: number) {
  class R { x = 1; get(): number { return k; } }
  return new R();
}
const refl = mkRefl(5);
for (const p in refl) console.log(p);
console.log(refl, JSON.stringify(refl), Object.keys(refl).join(), refl.get());
