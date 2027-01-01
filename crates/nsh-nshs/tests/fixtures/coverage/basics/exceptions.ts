// Exceptions: throw, try/catch/finally, runtime errors, unwinding.
try {
  throw new Error("boom");
} catch (e) {
  print("caught " + e.message + " (" + e.name + ")");
}

// Runtime errors are ordinary, catchable errors.
const arr = [1, 2];
try {
  print("" + arr[5]);
} catch (e) {
  print("index: " + e.message);
}

// Unwinding through several frames; the stack trace is recorded.
function level3(): void {
  throw new TypeError("deep");
}
function level2(): void {
  level3();
}
function level1(): string {
  try {
    level2();
    return "no";
  } catch (e) {
    return "from level1: " + e.message;
  }
}
print(level1());
try {
  level2();
} catch (e) {
  print(e.stack);
}

// `finally` runs on every exit.
let log = "";
function withFinally(fail: boolean): string {
  try {
    log += "t";
    if (fail) {
      throw new Error("x");
    }
    return "ok";
  } catch (e) {
    log += "c";
    return "caught";
  } finally {
    log += "f";
  }
}
print(withFinally(false) + " " + withFinally(true) + " " + log);

let steps = "";
for (let i = 0; i < 4; i++) {
  try {
    if (i == 1) {
      continue;
    }
    if (i == 3) {
      break;
    }
    steps += "b" + i;
  } finally {
    steps += "f" + i;
  }
}
print(steps);

// An exception passes through `finally` and is caught outside.
let log2 = "";
function inner(): void {
  try {
    throw new RangeError("r");
  } finally {
    log2 += "inner-finally ";
  }
}
try {
  inner();
} catch (e) {
  log2 += "outer-caught " + e.name;
}
print(log2);

// Custom error classes and narrowing with instanceof.
class ValidationError extends Error {
  constructor(public field: string) {
    super("invalid " + field);
    this.name = "ValidationError";
  }
}
try {
  throw new ValidationError("age");
} catch (e) {
  if (e instanceof ValidationError) {
    print(`validation: ${e.field} ${e.message}`);
  }
}

try {
  throw new Error("ignored");
} catch {
  print("catch without a binding");
}

const thrower = (): void => {
  throw new Error("from a closure");
};
try {
  thrower();
} catch (e) {
  print(e.message);
}

// Errors thrown inside catch replace the original one.
try {
  try {
    throw new Error("first");
  } catch (e) {
    throw new Error("second after " + e.message);
  }
} catch (e) {
  print(e.message);
}

throw new ValidationError("final");
