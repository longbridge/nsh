interface C { a?: Record<string, string> | null; b?: string }
const c: C = { a: { x: "1" } };
const n: C = {};
const d: Record<string, string> = { ...c.a, y: "2" };
console.log(JSON.stringify(d));
const d2: Record<string, string> = { ...n.a, y: "3" };
console.log(JSON.stringify(d2));
const e = { ...c.a };
console.log(JSON.stringify(e));
const f = { ...n.a, z: "4" };
console.log(JSON.stringify(f));
