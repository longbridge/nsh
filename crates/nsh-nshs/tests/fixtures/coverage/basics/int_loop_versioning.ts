// Internal integer optimization: results must match f64 semantics.
function sumTo(n: number): number {
  let s = 0;
  for (let i = 0; i < n; i++) s += i;
  return s;
}
function lastIdx(n: number): number {
  let i = 0;
  for (i = 0; i < n; i++) {}
  return i;
}
function fromInit(a: number, n: number): string {
  const out: number[] = [];
  for (let i = a; i < n; i++) { out.push(i); if (out.length > 5) break; }
  return out.join(",") + " " + (1 / out[0]);
}
function stepVar(st: number, n: number): string {
  const out: number[] = [];
  for (let j = 0; j <= n; j += st) { out.push(j); if (out.length > 6) break; }
  return out.join(",");
}
function down(n: number, lo: number): string {
  const out: number[] = [];
  for (let i = n; i >= lo; i--) { out.push(i); if (out.length > 5) break; }
  return out.join(",");
}
function downVar(n: number, st: number): string {
  const out: number[] = [];
  for (let i = n; i > 0; i -= st) { out.push(i); if (out.length > 5) break; }
  return out.join(",");
}
function idx(xs: number[], n: number): number {
  let s = 0;
  for (let i = 0; i < n; i++) s += xs[i];
  return s;
}
function nested(n: number): number {
  let c = 0;
  for (let i = 2; i <= n; i++) {
    for (let j = i * 2; j <= n; j += i) c += j % 7;
  }
  return c;
}
function big(): string {
  let c = 0;
  let last = 0;
  const start = 2147483640;
  for (let i = start; i < start + 20; i++) { c++; last = i; }
  return c + " " + last;
}
console.log(sumTo(10), sumTo(10.5), sumTo(NaN), sumTo(-3), sumTo(Infinity > 0 ? 5 : 0));
console.log(lastIdx(7), lastIdx(7.2), lastIdx(NaN), lastIdx(-1));
console.log(fromInit(0, 4), fromInit(-0, 3), fromInit(1.5, 5), fromInit(2147483646, 2147483650), fromInit(-2147483650, -2147483645));
console.log(stepVar(3, 10), stepVar(2.5, 10), stepVar(0.5, 2), stepVar(1e9, 3e9));
console.log(down(5, 1), down(5.5, 2), down(-2147483646, -2147483650));
console.log(downVar(10, 3), downVar(10, 0.5), downVar(3e9, 1e9));
console.log(idx([1, 2, 3, 4], 4), nested(100), big());
let t = 0;
for (let k = 0; k < 2.5; k += 1) t += k;
console.log(t);
