// One function type taken out of a union of function types is the function
// itself.
type A = (x: number) => string;
type B = (x: string, y: number) => string;
const a: A = (x) => "a" + x;
const b: B = (x, y) => "b" + x + y;
function pick(f: A | B, n: boolean): string {
  return n ? (f as A)(1) : (f as B)("s", 2);
}
console.log(pick(a, true), pick(b, false));
const u: A | B = Math.random() < 2 ? a : b;
console.log((u as A) === a, u === a, typeof u);
function opt(f: A | B | undefined) {
  return (f as A | undefined)?.(3) ?? "none";
}
console.log(opt(a), opt(undefined));
export {};
