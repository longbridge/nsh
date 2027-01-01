// Internal integer optimization: results must match f64 semantics.
const xs = [7, -7, 0, -0, 1e-310, 5e-324, 1e308, Infinity, NaN, 3];
const out: string[] = [];
for (const x of xs) out.push(String(x / 2) + "|" + String(x / 4) + "|" + String(x / 0.5) + "|" + String(x / 3) + "|" + String(1 / (x / 2)));
console.log(out.join(" "));
let a = 5; const z = 0; console.log((a | z), (a | 0) + 0.5);
