// Internal integer optimization: results must match f64 semantics.
function up(n: number): number { let c = 0; for (let i = 0; i < n; i++) c += i; return c; }
function upi(n: number): number { let c = 0; for (let i = 0; i <= n; i++) c += i; return c; }
function dn(n: number): number { let c = 0; for (let i = 10; i > n; i--) c += i; return c; }
function dni(n: number): number { let c = 0; for (let i = 10; i >= n; i--) c += i; return c; }
function from(a: number, n: number): number { let c = 0; for (let i = a; i < n; i += 3) c += i; return c; }
const ls = [0, 1, 5, 5.5, 4.0001, -0.5, -3.5, NaN, Infinity, -Infinity, -0, 2147483646.5, -2147483648.5, 7.999999];
for (const n of ls) {
  const a = n === Infinity || n > 1e6 ? 0 : up(n);
  const b = n === Infinity || n > 1e6 ? 0 : upi(n);
  const c = n === -Infinity || n < -1e6 ? 0 : dn(n);
  const d = n === -Infinity || n < -1e6 ? 0 : dni(n);
  console.log(n, a, b, c, d);
}
console.log(from(2147483640, 2147483647), from(2147483640, 2147483646.5), from(-2147483648, -2147483640), from(0.5, 10), from(-0, 4.5));
