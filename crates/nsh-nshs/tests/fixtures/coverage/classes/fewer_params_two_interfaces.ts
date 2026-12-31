// A method with fewer parameters than two interfaces declare, whose further
// parameters have different types (which the collector must tell apart).
interface TakesText { m(a: number, b: string): string }
interface TakesNumber { m(a: number, b: number): string }
class C {
  m(a: number): string {
    const parts: string[] = [];
    for (let i = 0; i < 200; i++) parts.push("x" + (i + a));
    return parts[parts.length - 1];
  }
}
function text(x: TakesText): string { return x.m(1, "s"); }
function num(x: TakesNumber, n: number): string { return x.m(2, n); }
console.log(text(new C()));
for (let k = 1; k < 4; k++) console.log(num(new C(), 1e-310 * k), num(new C(), 12345.678 * k));
