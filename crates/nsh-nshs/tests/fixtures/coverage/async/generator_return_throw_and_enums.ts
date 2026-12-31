// Generator.prototype.return / throw, for...of early break cleanup,
// declare enum, declare namespace, heterogeneous enums, arbitrary enum reverse mapping.

// 1. Generator.prototype.return() with try/finally (including yielding in finally)
const events: string[] = [];
function* withFinally(): Generator<number, string> {
  try {
    events.push("start");
    yield 1;
    events.push("after1");
    yield 2;
    return "normal";
  } finally {
    events.push("finally");
  }
}

const g1 = withFinally();
const r1 = g1.next();
const r2 = g1.return("stopped");
const r3 = g1.next();
print("g1:" + r1.value + ":" + r1.done + "|" + r2.value + ":" + r2.done + "|" + r3.done);

// 2. for...of early break triggers generator finally
const g2 = withFinally();
for (const x of g2) {
  events.push("got:" + x);
  if (x === 1) break;
}
print("events:" + events.join(","));

// 3. Generator.prototype.throw() caught inside generator & recovery yield
function* catchGen(): Generator<string, string> {
  try {
    yield "first";
    yield "second";
  } catch (e) {
    yield "caught:" + (e as Error).message;
  }
  return "done";
}
const g3 = catchGen();
const t1 = g3.next();
const t2 = g3.throw(new Error("boom"));
const t3 = g3.next();
print("throw:" + t1.value + "|" + t2.value + "|" + t3.value + ":" + t3.done);

// Uncaught throw marks generator done and propagates
function* rawGen(): Generator<number> {
  yield 10;
  yield 20;
}
const g4 = rawGen();
g4.next();
let uncaughtMsg = "";
try {
  g4.throw(new Error("fatal"));
} catch (e) {
  uncaughtMsg = (e as Error).message;
}
print("uncaught:" + uncaughtMsg + ":" + g4.next().done);

// 4. declare enum & declare namespace
declare enum AmbientCode {
  Ok = 200,
  NotFound = 404,
}
declare namespace AmbientNS {
  interface Item {
    id: number;
    label: string;
  }
  enum Mode {
    Fast = 1,
    Safe = 2,
  }
}
const item: AmbientNS.Item = { id: AmbientCode.Ok, label: "ok" };
print("ambient:" + item.id + ":" + AmbientCode.NotFound + ":" + AmbientNS.Mode.Fast);

// 5. Heterogeneous enum (mixed numbers and strings)
enum Mixed {
  No = 0,
  Yes = "YES",
  Retry = 2,
}
const m1: Mixed = Mixed.No;
const m2: Mixed = Mixed.Yes;
const m3: Mixed = Mixed.Retry;
print("mixed:" + m1 + ":" + m2 + ":" + m3);

// 6. Arbitrary numeric enum reverse mapping (negative, large, bitflags)
enum BigFlags {
  Neg = -5,
  Zero = 0,
  Big = 100000,
  Flag = 1 << 20,
}
const negKey: number = -5;
const bigKey: number = 100000;
const flagKey: number = 1 << 20;
print("rev:" + BigFlags[negKey] + ":" + BigFlags[bigKey] + ":" + BigFlags[flagKey]);
