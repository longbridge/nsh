// Overloaded methods and functions implementing an interface's overloaded
// method.
interface Store {
  get(k: string): string;
  get(k: number): number;
}
class S implements Store {
  get(k: string): string;
  get(k: number): number;
  get(k: string | number): string | number {
    return typeof k === "string" ? k + "!" : k + 1;
  }
}
const s: Store = new S();
console.log(s.get("a"), s.get(1));
interface Ev {
  on(e: "a", f: (x: number) => void): void;
  on(e: "b", f: (x: string, y: number) => void): void;
}
class E1 implements Ev {
  on(e: "a", f: (x: number) => void): void;
  on(e: "b", f: (x: string, y: number) => void): void;
  on(e: string, f: ((x: number) => void) | ((x: string, y: number) => void)): void {
    console.log("on", e);
    if (e === "a") (f as (x: number) => void)(1);
    else (f as (x: string, y: number) => void)("s", 2);
  }
}
const e: Ev = new E1();
e.on("a", (x) => console.log(x + 1));
e.on("b", (x, y) => console.log(x.length + y));
function ov(k: string): string;
function ov(k: number, z?: boolean): number;
function ov(k: string | number, z?: boolean): string | number {
  return typeof k === "string" ? k : z ? -k : k;
}
console.log(ov("q"), ov(2), ov(2, true));
const o2: Store = { get: ov };
console.log(o2.get("q"), o2.get(2));
interface P {
  c(tag: "a"): { a: number };
  c(tag: "b"): { b: string };
  c(tag: string): object;
}
class PC implements P {
  c(tag: "a"): { a: number };
  c(tag: "b"): { b: string };
  c(tag: string): object;
  c(tag: string): any {
    return tag === "a" ? { a: 1 } : { b: "x" };
  }
}
const p: P = new PC();
console.log(p.c("a").a, p.c("b").b);
