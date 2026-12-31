// Closures, arrow functions and function values.
const add = (a: number, b: number): number => a + b;
print("add " + add(2, 3));

// Parameter and return types from context.
const twice: (x: number) => number = (x) => x * 2;
print("twice " + twice(21));

// Mutable captured variables are shared through a box.
function makeCounter(start: number): () => number {
  let n = start;
  return () => {
    n += 1;
    return n;
  };
}
const c1 = makeCounter(10);
const c2 = makeCounter(100);
c1();
c1();
print(`counters ${c1()} ${c2()}`);

// Immutable captured values are copied.
function adder(k: number): (x: number) => number {
  return (x) => x + k;
}
const add5 = adder(5);
const neg = (x: number): number => -x;
function apply(f: (x: number) => number, v: number): number {
  return f(v);
}
function compose(f: (x: number) => number, g: (x: number) => number): (x: number) => number {
  return (x) => f(g(x));
}
print(`add5 ${add5(1)} apply ${apply((x) => x * x, 7)} compose ${compose(add5, neg)(3)}`);

// Top-level and host functions as values.
function square(x: number): number {
  return x * x;
}
const fs: ((x: number) => number)[] = [square, add5, neg, (x) => x / 2];
let line = "";
for (const f of fs) {
  line += f(3) + " ";
}
print("fs " + line);
const p: (s: string) => void = print;
p("print used as a value");

// Two closures sharing one variable.
function shared(): string {
  let log = "";
  const a = (s: string): void => {
    log += s;
  };
  const b = (): string => log;
  a("x");
  a("y");
  return b();
}
print("shared " + shared());

// Captures through two levels of nesting.
function outer(a: number): () => () => number {
  let b = 1;
  return () => {
    b++;
    return () => a + b;
  };
}
const mid = outer(10);
const inner1 = mid();
const inner2 = mid();
print(`nested ${inner1()} ${inner2()}`);

// Nested function declarations and named function expressions recurse.
function fact(n: number): number {
  function go(k: number, acc: number): number {
    return k <= 1 ? acc : go(k - 1, acc * k);
  }
  return go(n, 1);
}
const fib = function f(n: number): number {
  return n < 2 ? n : f(n - 1) + f(n - 2);
};
print(`fact ${fact(10)} fib ${fib(15)}`);

// Arrow functions use the enclosing `this`.
class Account {
  balance = 0;
  deposit(amounts: number[]): void {
    const add = (x: number): void => {
      this.balance += x;
    };
    for (const a of amounts) {
      add(a);
    }
  }
}
const acc = new Account();
acc.deposit([1, 2, 3]);
print("balance " + acc.balance);

// Function values in fields and object literals.
class Button {
  onClick: () => string;
  constructor(f: () => string) {
    this.onClick = f;
  }
}
const btn = new Button(() => "clicked");
interface Handler {
  name: string;
  run: (x: number) => number;
}
const h: Handler = { name: "h", run: (x) => x + 1 };
print(`${btn.onClick()} ${h.name} ${h.run(41)}`);

// `for...of` gives every iteration its own variable.
const getters: (() => string)[] = [];
for (const w of ["a", "b", "c"]) {
  getters.push(() => w);
}
let gs = "";
for (const g of getters) {
  gs += g();
}
print("per-iteration " + gs);

// Many closures survive collections.
const fns: (() => number)[] = [];
for (let i: number = 0; i < 500; i++) {
  const v = i;
  fns.push(() => v * 2);
}
let sum = 0;
for (const f of fns) {
  sum += f();
}
print("sum " + sum);
const f1 = square;
print(`identity ${f1 == f1}`);
