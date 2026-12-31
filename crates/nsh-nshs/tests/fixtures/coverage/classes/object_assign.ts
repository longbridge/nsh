// `Object.assign` is not provided (design doc 11.14): objects do not grow
// fields. Merging is a spread; copying into an object assigns its fields.
class Point {
  x = 0;
  y = 0;
  label = "";
}
interface Opts {
  x: number;
  label: string;
}
const p = new Point();
const o: Opts = { x: 3, label: "a" };
for (const k in o) {
  p[k] = o[k];
}
p.y = 7;
console.log(p.x, p.y, p.label);
const merged = { ...{ a: 1, b: "x" }, ...{ b: "y" }, ...{ c: true } };
console.log(merged.a, merged.b, merged.c, JSON.stringify(merged));
const d: Record<string, number> = { k: 1 };
const extra: Record<string, number> = { m: 2 };
for (const k in extra) {
  d[k] = extra[k];
}
console.log(JSON.stringify(d));
const q = new Point();
const parsed = JSON.parse<{ x: number; y: number }>('{"x": 4, "y": 6}');
for (const k in parsed) {
  q[k] = parsed[k];
}
console.log(q.x, q.y);
