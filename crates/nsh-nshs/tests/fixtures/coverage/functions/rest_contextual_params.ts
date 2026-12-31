function t(f: (...a: string[]) => void): void { f("x", "y"); }
t((a, b) => console.log(a.length, b));
t((a) => console.log(a.length));
t((a, ...b) => console.log(a.length, b.length));
t(() => console.log("none"));
type H = (k: number, ...rest: boolean[]) => string;
const h: H = (k, a, b) => `${k} ${a} ${b}`;
console.log(h(1, true), h(2, false, true));
function u(f: (...a: any[]) => void): void { f(1, "y"); }
u((a, b) => console.log(a, b)); u((...a) => console.log(a.length));
function t2(f: (...a: string[]) => void): void { f("x", "y"); f("z"); }
t2((a: string, b: string) => console.log(a, b));
t2((a?: string) => console.log(a));
t2((...[a, b]) => console.log(a, b));
t2((...[a, ...b]: string[]) => console.log(a, b.length));
const xs = ["q"]; const [m, n] = xs; console.log(m, n);
const ns = [1]; const [i, j] = ns; console.log(i, j);
