// `undefined` for a parameter with a default value gives it that value,
// also before other arguments, and in generic functions.

function f1(a: number = 1, b: number = 2, c: string = "c"): string { return a + "," + b + "," + c; }
const n1: number | undefined = [undefined, 3][0];
console.log(f1(undefined, 5), f1(n1, n1, "x"), f1(n1), f1(7, undefined, undefined));

function pad2(s: string, w: number = 8): string { return s.padStart(w, "."); }
const m2 = new Map<string, number>([["a", 3]]);
console.log(pad2("x", m2.get("a")), pad2("x", m2.get("b")));

function g3<T>(x: T, y: string = "a"): string { return "A" + x + y.toUpperCase(); }
function h3<T>(x: T, y: T | string = "a"): string { return "A" + x + y; }
const s3: string | undefined = [undefined, "q"][0];
console.log(g3(1, s3), g3<number>(1, s3), h3(1, s3));

function f4(y: number | undefined = 1, z: string | null = "z"): string { return y + "" + z; }
const n4: number | undefined = [undefined, 3][0];
console.log(f4(undefined), f4(n4), f4(), f4(2, null), f4(n4, undefined));
class A4 { m(y: number | undefined = 1) { return "A" + y; } }
class B4 extends A4 { m(y?: number) { return "B" + y; } }
for (const a of [new A4(), new B4()]) console.log(a.m(), a.m(n4), a.m(4));

function f5(x: any = 1, y: unknown = "u") { return x + ":" + y; }
const u5: any = undefined; const w5: unknown = undefined;
console.log(f5(), f5(u5), f5(u5, w5), f5(undefined, undefined), f5(null, 3));
class A5 { m(x: any = 1) { return "A" + x; } } class B5 extends A5 { m(x: number = 2) { return "B" + x; } }
for (const a of [new A5(), new B5()]) console.log(a.m(), a.m(undefined), a.m(7));
const g5 = (x: number | undefined = 4) => x; console.log(g5(), g5(undefined), g5(3));
