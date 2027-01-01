export {};
{
const m = {} as Record<"a" | "b", number[]>; const k = "a" as "a" | "b"; const r = (m[k] ||= []); console.log(r); r.push(1); console.log(m);
const m2 = {} as Record<"a" | "b", number[]>; m2.a ||= []; m2.a.push(2); console.log(m2); const m3 = {} as Record<"a" | "b", number[]>; (m3[k] ??= []).push(3); console.log(m3); m3[k] = [9]; console.log(m3, m3[k]);
}
{
type R = { a: number[]; b: number[] };
const k = "a" as "a" | "b";
const m1: R = { a: [], b: [] }; m1[k] = [1]; console.log(m1);
const m2 = {} as R; m2.a = [1]; console.log(m2);
const m3 = {} as R; m3[k] = [2]; console.log(m3, m3[k], m3.a);
const m4 = {} as R; const r4 = (m4[k] = [2]); console.log(r4);
const m5 = {} as R; m5[k] ||= [3]; console.log(m5);
const m6 = {} as R; const r6 = (m6[k] ||= [3]); console.log(r6, m6);
}
{
type R = { a: number[]; n: number; s: string };
const k = "a" as "a" | "n";
const m1 = {} as R; m1.a ||= [3]; console.log(m1);
const m2 = {} as R; m2.a ??= [3]; m2.n ??= 4; m2.s ||= "x"; console.log(m2);
const m3 = {} as R; console.log(m3.a || [5], m3.n ?? 6, m3.s || "d", m3.a ? "t" : "f", m3.a === undefined, m3.n === undefined);
const o = {} as { [K in "a" | "b"]: { v: number } }; const kk = "a" as "a" | "b"; if (!o[kk]) o[kk] = { v: 1 }; console.log(o, o[kk] ?? "none", o.b ?? "none", o[kk]?.v);
}
