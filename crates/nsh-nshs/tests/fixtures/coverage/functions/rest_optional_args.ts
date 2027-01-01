function r(...args: any[]): any { return args.length; }
interface R { r(p: string, e?: string): number; }
const a: R = { r: r };
console.log(a.r("a"), a.r("a", "utf8"));
const g: (a: string, b?: string) => number = r;
console.log(g("a"), g("a", "b"));
class C { r(...args: any[]): any { return args.length; } }
const c: R = new C();
console.log(c.r("a"), c.r("a", "utf8"));
