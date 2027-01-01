// Internal integer optimization: results must match f64 semantics.
function f1(n: number): number {
  let acc = 0;
  for (let i = 0; i < n; i++) acc = ((acc + i + 1) * 3) & 1023;
  return acc;
}
function f2(n: number): string {
  // products crossing 2^32 then ToInt32
  const out: number[] = [];
  for (let i = 0; i < n; i++) {
    const a = (i * 65537) | 0;
    const b = ((a + 2147483000) * 3) | 0;
    out.push(b);
  }
  return out.slice(-3).join(",");
}
function f3(n: number): string {
  // -0 hazards
  const out: string[] = [];
  for (let i = -2; i < n; i++) {
    const z = i * 0;
    const y = 0 * -i;
    out.push(String(1 / z) + ":" + String(1 / y) + ":" + ((z * -1) | 0));
  }
  return out.join(" ");
}
function f4(): string {
  let x = 0;
  for (let k = 0; k < 60; k++) x = x * 2 + 1; // grows past 2^53
  return x + " " + (x | 0) + " " + (x >>> 0);
}
function f5(n: number): number {
  let s = 0;
  for (let i = 0; i < n; i++) {
    const t = (i & 7) - 4;
    s = (s + t * t * t) | 0;
  }
  return s;
}
function f6(): string {
  const big = 4503599627370496; // 2^52
  let a = big;
  const r = (a + a) | 0;
  const r2 = (a * 3) >> 1;
  return r + " " + r2 + " " + ((-big * 2) | 0);
}
console.log(f1(1000), f1(0), f2(50), f3(2), f4(), f5(1000), f6());
