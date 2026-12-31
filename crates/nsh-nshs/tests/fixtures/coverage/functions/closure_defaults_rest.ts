// Default and rest parameters of arrow functions and nested functions.
const f = (x: number, y = 2) => x + y;
console.log(f(1), f(1, 5));
const sum = (...xs: number[]) => xs.reduce((a, b) => a + b, 0);
console.log(sum(1, 2, 3), sum());
const g = (a: string, b: string = a + "!", ...rest: string[]) => a + b + rest.join("-");
console.log(g("x"), g("x", "y"), g("x", "y", "p", "q"));
function outer(k: number): number {
  function inner(n: number, m: number = k): number { return n * m; }
  const sq = (...ns: number[]) => ns.map((n) => inner(n)).join(",");
  console.log(sq(1, 2, 3));
  return inner(3) + inner(3, 1);
}
console.log(outer(10));
type Op = (a: number, b?: number) => number;
const op: Op = (a, b = 100) => a + b;
console.log(op(1), op(1, 2));
const opt: (a: number, b?: number) => string = (a, b) => `${a} ${b}`;
console.log(opt(1), opt(1, 2));
const variadic: (...xs: string[]) => number = (...xs) => xs.length;
console.log(variadic("a", "b"), variadic(...["q"]));
const obj = ({ a, b }: { a: number; b: number } = { a: 1, b: 2 }) => a * b;
console.log(obj(), obj({ a: 3, b: 4 }));

// Hoisted function declarations.
function outerHoist(n: number): string {
  const parts: string[] = [];
  parts.push(even(n) ? "even" : "odd");
  parts.push(String(fact(n)));
  parts.push(wrap("x"));
  return parts.join(" ");
  function wrap(s: string): string { return bracket(s) + "!"; }
  function bracket(s: string): string { return "[" + s + "]"; }
  function fact(k: number): number { return k <= 1 ? 1 : k * fact(k - 1); }
  function even(k: number): boolean { return k % 2 === 0; }
}
console.log(outerHoist(5));
function uses(): number {
  let base = 10;
  function add(x: number): number { return base + x; }
  base = 20;
  return add(1);
}
console.log(uses());

// Return types of recursive functions.
function fib(n: number) { if (n < 2) return n; return fib(n - 1) + fib(n - 2); }
function isEven(n: number) { return n === 0 ? true : isOdd(n - 1); }
function isOdd(n: number) { return n === 0 ? false : isEven(n - 1); }
function join(xs: string[], i: number) { if (i >= xs.length) return ""; return xs[i] + join(xs, i + 1); }
class Depth { depth(n: number) { return n === 0 ? 0 : 1 + this.depth(n - 1); } }
function outerRec() {
  function count(n: number) { return n === 0 ? 0 : 1 + count(n - 1); }
  const sum = function s(n: number) { return n === 0 ? 0 : n + s(n - 1); };
  return count(4) + sum(4);
}
console.log(fib(10), isEven(4), isOdd(4), join(["a", "b"], 0), new Depth().depth(3), outerRec());

// Spread arguments.
function add(a: number, b: number, c: number): number { return a + b + c; }
const nums = [1, 2, 3];
console.log(Math.max(...nums), Math.min(0.5, ...nums), Math.max(...[] as number[]));
console.log(add(nums[0], nums[1], nums[2]));
const t: [number, string] = [4, "s"];
function pair(n: number, s: string): string { return s + n; }
console.log(pair(...t));
function rest(first: string, ...more: number[]): number { return more.length; }
console.log(rest("a", ...nums));
const ints: number[] = [3, 9, 2];
console.log(Math.max(...ints));

// Several declarations in a for header.
const outs: string[] = [];
for (let i = 0, j = 10; i < j; i += 3, j -= 2) outs.push(`${i}:${j}`);
console.log(outs.join(" "));
const fns: (() => number)[] = [];
for (let i = 0, k = 100; i < 3; i++) fns.push(() => i + k);
console.log(fns.map((f) => f()).join(","));

// Variables declared without a type or value.
let later;
later = 5;
console.log(later);
function fu(b: boolean) {
  let y;
  if (b) y = 1; else y = "one";
  let z;
  z = [1, 2];
  z.push(3);
  return `${y} ${z.length}`;
}
console.log(fu(true), fu(false));

// Optional call of a value that is always undefined.
let na: number | null = null;
na ??= 4;
const nf: (() => number) | undefined = undefined;
console.log(na, nf?.());

// A function declaration with a rest parameter used as a value keeps it.
function countAll(...xs: number[]): number {
  return xs.length;
}
const counter: (...xs: number[]) => number = countAll;
const counter2 = countAll;
print(`${counter(1, 2)} ${counter2(1, 2, 3)} ${counter()}`);
