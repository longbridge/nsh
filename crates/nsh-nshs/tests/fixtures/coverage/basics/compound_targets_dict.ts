// As compound_targets.ts, for entries of dictionaries.
const d: Record<string, number> = { a: 1, b: 2, a1: 5 };
let n = 0;
function key(): string { n++; return "a"; }
d[key()] += 10; console.log(n, d.a);
d[key()]++; console.log(n, d.a);
++d[key()]; console.log(n, d.a);
let i = 0; const m: Record<number, number> = { 0: 1, 1: 7 };
m[i++] += 5; console.log(i, m[0], m[1]);
function obj(): Record<string, number> { n += 100; return d; }
obj()["b"] *= 4; console.log(n, d.b); obj().b++; console.log(n, d.b);
const s: Record<string, string> = {}; s[key()] = "q"; s[key()] += "w"; console.log(n, s.a);
const u: Record<string, number | undefined> = {}; u[key()] ??= 4; u[key()] ??= 5; console.log(n, u.a);
