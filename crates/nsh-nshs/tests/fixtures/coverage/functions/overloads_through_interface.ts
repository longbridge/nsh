function r(p0: string): number;
function r(p0: string, p1: "utf8"): string;
function r(...args: any[]): any { return args.length > 1 ? "text" : 2; }
interface R { r(p: string): number; r(p: string, e: "utf8"): string; }
const a: R = { r: r };
console.log(a.r("a"), a.r("a", "utf8"));
const b: R = { r };
console.log(b.r("a"), b.r("a", "utf8"));
function q(p0: string): Promise<number>;
function q(p0: string, p1: "utf8"): Promise<string>;
function q(...args: any[]): Promise<any> { return Promise.resolve<any>(args.length > 1 ? "text" : 2); }
interface Q { q(p: string): Promise<number>; q(p: string, e: "utf8"): Promise<string>; }
const c: Q = { q };
console.log(await c.q("a"));
console.log(await c.q("a", "utf8"));
