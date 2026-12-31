// Destructuring: patterns and defaults under computed keys, defaults of array elements, the rest of an object with accessors.
const o = { get x() { return 1; }, y: 2 }; const { x, ...r } = o; console.log(x, r); const { y, ...s } = o; console.log(y, s.x, Object.keys(s));
const m = { a: 1, hi() { return "hi"; }, get g() { return 5; } }; const { a, ...mr } = m; console.log(a, mr.hi(), mr.g);
type V = { n: number; t?: string }; const vs: V[] = [{ n: 1, t: "a" }]; const [p = { n: -1 }, q = { n: -2 }] = vs; console.log(p.n, q.n, p.t);
const [h = "d", i = "e"] = "k:".split(":").filter(Boolean); console.log(h, i); let c = 0; const next = () => [++c, ++c]; const [n1 = 0, n2 = 0, n3 = 9] = next(); console.log(n1, n2, n3, c);
const o2 = { get x() { return 1; }, y: 2 }; const { x: xx, ...rr } = o2; console.log(xx, rr); const k = "y" as const; const { [k]: z = 5 } = o2; console.log(z); label: for (const i of [1,2]) for (const j of [1,2]) { if (j === 2) continue label; console.log(i,j); }
const d: Record<string, { n: number; t?: string }> = { a: { n: 1 }, b: { n: 2, t: "T" } }; const kk = "b"; const { [kk]: { n, t: tt = "none" }, a: { t: ta = "na" } } = d; console.log(n, tt, ta);
function pick(key: string) { const { [key]: v = { n: -1 }, ...others } = d; return [v.n, Object.keys(others).length]; } console.log(pick("a"), pick("zz"));
