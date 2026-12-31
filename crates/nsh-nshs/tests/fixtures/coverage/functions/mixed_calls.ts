// Calls between code with exception handlers (interpreted) and code
// without (compiled to native code when the JIT is on). The output must be
// the same in every mode.

class AppError extends Error {
  constructor(
    message: string,
    public code: number,
  ) {
    super(message);
  }
}

// Has a handler: interpreted.
function risky(n: number): number {
  try {
    if (n > 2) {
      throw new AppError("too big", n);
    }
  } finally {
    print("risky finally " + n);
  }
  return n * 2;
}

// No handler: native, calls back into the interpreter.
function middle(n: number): number {
  return risky(n) + 1;
}

function outer(n: number): string {
  try {
    return "ok " + middle(n);
  } catch (e) {
    if (e instanceof AppError) {
      return "AppError " + e.code + "\n" + e.stack;
    }
    return "other";
  }
}

print(outer(1));
print(outer(5));

// Closures created and called by native code.
function mapAll(xs: number[], f: (x: number) => number): number[] {
  const out: number[] = [];
  for (const x of xs) {
    out.push(f(x));
  }
  return out;
}
const scale: number = 3;
const ys = mapAll([1, 2, 3], (x: number): number => x * scale);
print("" + ys[0] + "," + ys[1] + "," + ys[2]);

// Interface calls from native code into interpreted methods.
interface Shape {
  area(): number;
}
class Sq implements Shape {
  constructor(public s: number) {}
  area(): number {
    return this.s * this.s;
  }
}
class Bad implements Shape {
  area(): number {
    try {
      throw new Error("no area");
    } finally {
      print("Bad.area finally");
    }
  }
}
function total(shapes: Shape[]): number {
  let t = 0;
  for (const s of shapes) {
    t += s.area();
  }
  return t;
}
function safeTotal(shapes: Shape[]): string {
  try {
    return "" + total(shapes);
  } catch (e) {
    return e.stack;
  }
}
print(safeTotal([new Sq(2), new Sq(3)]));
print(safeTotal([new Sq(2), new Bad()]));

// Virtual calls with an interpreted override.
class Animal {
  name(): string {
    return "animal";
  }
  greet(): string {
    return "I am " + this.name();
  }
}
class Parrot extends Animal {
  name(): string {
    try {
      return "parrot";
    } finally {
      print("Parrot.name finally");
    }
  }
}
const animals: Animal[] = [new Animal(), new Parrot()];
for (const a of animals) {
  print(a.greet());
}

// Native and interpreted frames alternate, allocating as they go.
function nativeSum(n: number): number {
  if (n == 0) {
    return 0;
  }
  const s = "x" + n;
  return interpSum(n - 1) + s.length;
}
function interpSum(n: number): number {
  try {
    return nativeSum(n);
  } catch (e) {
    return -1;
  }
}
print("" + interpSum(300));

// An error raised deep inside alternating frames reports all of them.
function nativeDive(n: number): number {
  if (n == 0) {
    throw new RangeError("bottom reached");
  }
  return interpDive(n - 1);
}
function interpDive(n: number): number {
  try {
    return nativeDive(n);
  } finally {
    print("unwinding " + n);
  }
}
function dive(): string {
  try {
    interpDive(3);
    return "";
  } catch (e) {
    return e.stack;
  }
}
print(dive());
