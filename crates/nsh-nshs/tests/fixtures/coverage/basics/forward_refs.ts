// Closures referring to variables and functions declared later in their
// block, and module constants read by functions checked before them.
function terminal(): string {
  const lines: string[] = [];
  const run = (command: string) => {
    lines.push("> " + command);
    shell(command);
  };
  const shell = (command: string) => {
    lines.push("sh " + command);
  };
  run("ls");
  run("pwd");
  return lines.join(",");
}
console.log(terminal());

// A function declaration referring to the block's variables, used by
// another one declared before it.
function tickers(): string {
  let count = 0;
  function all(): string {
    return [1, 2].map((q) => one(q)).join("|");
  }
  function one(q: number) {
    count++;
    return "t" + q + ":" + count;
  }
  const peek = () => later();
  function later() {
    return all();
  }
  return peek();
}
console.log(tickers());

// Mutually recursive closures, one of them without a return type, and a
// chain whose types need a later declaration.
function player(): string {
  const log: string[] = [];
  let index = 0;
  const ping = (n: number): void => {
    log.push("ping" + n);
    if (n > 0) pong(n - 1);
  };
  const pong = (n: number) => {
    log.push("pong" + n);
    if (n > 0) ping(n - 1);
  };
  ping(3);
  const run = () => next(true);
  const load = (i: number) => {
    index = i % 3;
    log.push("load" + index);
  };
  function next(ended = false) {
    if (ended) return load(index + 1);
    log.push("skip");
  }
  run();
  run();
  return log.join(",");
}
console.log(player());

// A `let` assigned by a closure declared before it.
function counter(): string {
  const inc = () => {
    count += 2;
    return count;
  };
  let count = 10;
  return inc() + "," + inc();
}
console.log(counter());

// A function declaration referring to its block's variables is created
// before the first statement referring to it when they are declared
// before that (as JavaScript hoists it).
function hoisted(): string {
  let n = 1;
  const call = () => f();
  const first = call();
  function f() {
    return n++;
  }
  return first + "," + call();
}
console.log(hoisted());

// Otherwise calling it before its declaration throws (a `TypeError`; in
// JavaScript the variable's `ReferenceError`).
function early(): string {
  const call = () => f();
  try {
    call();
  } catch (e) {
    return "early: " + (e instanceof Error);
  }
  let n = 1;
  function f() {
    return n;
  }
  return "late";
}
console.log(early());

export function view(): string {
  return TODAY + "!";
}
export const views = [view];
const TODAY = "day" + 1;
console.log(views[0]());
