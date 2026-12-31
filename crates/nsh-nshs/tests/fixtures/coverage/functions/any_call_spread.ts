function tick(f: (...args: any[]) => void, ...args: any[]): void { f(...args); }
tick((v) => console.log("got", v), 3);
const f: any = (a: number, b: number) => console.log(a + b);
tick(f, 1, 2);
try { tick(null as any); } catch (e) { console.log(e.name); }
const g: any = (a: number, b: number) => a + b; const xs = [1, 2]; console.log(g(...xs), g(...[4], 5));
const o: any = { join(...xs: string[]) { return xs.join("-"); }, n: [1, 2, 3] };
console.log(o.join(...["a", "b"], "c"), o.n.concat(...[[4], [5]]).length);
class P { constructor(readonly x: number, readonly y: number) {} }
const point = new (P as any)(...xs); console.log(point.x, point.y, point instanceof P);
