// Targets of compound assignments, `++` and `||=` are evaluated once.
let n = 0;
function f(): number { n++; return 0; }
const a: (number | undefined)[] = [undefined, 5];
a[f()] ??= 3; console.log(n, a[0], a[1]);
let i = 0; const b: number[] = [0, 0, 7]; b[i++] ||= 9; console.log(i, b.join());
b[++i] &&= 1; console.log(i, b.join());
class Q { v: number | null = null; w = 1; }
const q = new Q(); function g(): Q { n += 10; return q; }
g().v ??= 8; console.log(n, q.v); g().w &&= 6; console.log(n, q.w); g()["w"] ||= 3; console.log(n, q.w);
const x: any = { k: 0 }; function h(): any { n += 100; return x; }
h().k ||= 4; console.log(n, x.k); h()["z"] ??= "zz"; console.log(n, x.z);
h().k += 2; h()["k"]++; console.log(n, x.k);
g().w += 1; g().w++; console.log(n, q.w); b[i++] += 1; console.log(i, b.join());
class S { static c = 0; #p = 0; get p(): number { return this.#p; } set p(v: number) { S.c++; this.#p = v; } }
const s = new S(); function gs(): S { n += 1000; return s; } gs().p ||= 5; gs().p += 1; gs().p++; console.log(n, s.p, S.c);
