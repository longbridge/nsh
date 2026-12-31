interface O { name?: string | null }
const o: O = { name: null };
const n = o.name || "anon";
const z: number = Number("0");
const e: string = String("");
console.log(n, z || 5, e && "x", e || "fallback");
const a = [7];
const v = a.length && a[0];
console.log(v);
class P { x = 1; }
function get(b: boolean): P | null { return b ? new P() : null; }
console.log((get(false) && get(true)!.x) ?? -1);
const p = get(true);
console.log(p && p.x, (p || 0) !== 0);
const flag = true;
console.log(flag && 1, !flag || "s");
if (o.name || z) console.log("no"); else console.log("both falsy");
let s: string = o.name || "def";
console.log(s, typeof (z || "q"));
