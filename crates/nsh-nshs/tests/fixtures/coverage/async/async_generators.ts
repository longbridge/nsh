// C7c: async function*, AsyncGenerator, and for await.

function delay<T>(ms: number, value: T): Promise<T> {
  return new Promise<T>((resolve) => {
    setTimeout(() => resolve(value), ms);
  });
}

// 1. Basic async generator + for await inside async function.
async function* rangeAsync(n: number): AsyncGenerator<number> {
  for (let i = 0; i < n; i++) {
    const v = await delay(1, i * 2);
    yield v;
  }
}

async function testBasic(): Promise<void> {
  const out: number[] = [];
  for await (const x of rangeAsync(4)) {
    out.push(x);
  }
  console.log("basic:", out);
}

// 2. Async generator with return v and next(v).
async function* asyncAcc(): AsyncGenerator<number, string, number> {
  const first = await Promise.resolve(10);
  const a: number = yield first;
  const second = await delay(1, first + a);
  const b: number = yield second;
  return "sum=" + (second + b);
}

async function testNextReturn(): Promise<void> {
  const g = asyncAcc();
  const r1 = await g.next();
  const r2 = await g.next(5);
  const r3 = await g.next(20);
  console.log("next-ret:", r1, r2, r3);
}

// 3. Async generator expression, nested async generator, class method, Symbol.asyncIterator.
class AsyncCounter {
  constructor(private limit: number) {}
  async *values(): AsyncGenerator<number> {
    for (let i = 1; i <= this.limit; i++) {
      yield await Promise.resolve(i);
    }
  }
  async *[Symbol.asyncIterator](): AsyncGenerator<number> {
    for (let i = 0; i < this.limit; i++) {
      yield await Promise.resolve(i * 10);
    }
  }
}

class ManualAsyncIter {
  private i = 0;
  async next(): Promise<IteratorResult<string>> {
    if (this.i >= 2) {
      return { value: undefined, done: true };
    }
    const cur = this.i++;
    return { value: "m" + cur, done: false };
  }
  [Symbol.asyncIterator](): ManualAsyncIter {
    return this;
  }
}

async function testForms(): Promise<void> {
  const expr = async function* (tag: string): AsyncGenerator<string> {
    yield tag + "1";
    yield await Promise.resolve(tag + "2");
  };
  const inferred: () => AsyncGenerator<number> = async function* () {
    yield await Promise.resolve(42);
  };
  async function* nested(n: number): AsyncGenerator<number> {
    for (let i = 0; i < n; i++) yield i;
  }
  const a: string[] = [];
  for await (const s of expr("e")) a.push(s);
  const b: number[] = [];
  for await (const x of inferred()) b.push(x);
  for await (const x of nested(3)) b.push(x);
  const c: number[] = [];
  const ac = new AsyncCounter(3);
  for await (const x of ac.values()) c.push(x);
  const d: number[] = [];
  for await (const x of ac) d.push(x);
  const m: string[] = [];
  for await (const s of new ManualAsyncIter()) m.push(s);
  console.log("forms:", a, b, c, d, m);
}

// 4. for await over sync iterables (Promise[], number[], sync Generator), break/continue/destructuring.
function* syncPromises(): Generator<Promise<number>> {
  yield delay(1, 100);
  yield Promise.resolve(200);
}

async function testForAwaitSync(): Promise<void> {
  const a: number[] = [];
  for await (const x of [delay(1, 1), Promise.resolve(2), delay(1, 3)]) {
    a.push(x);
  }
  const b: number[] = [];
  for await (const x of [10, 20, 30]) {
    if (x === 20) continue;
    b.push(x);
  }
  const c: number[] = [];
  for await (const x of syncPromises()) {
    c.push(x);
  }
  const pairs: string[] = [];
  async function* pairGen(): AsyncGenerator<[string, number]> {
    yield ["a", 1];
    yield ["b", 2];
    yield ["c", 3];
  }
  for await (const [k, v] of pairGen()) {
    if (k === "b") break;
    pairs.push(k + v);
  }
  console.log("sync-for-await:", a, b, c, pairs);
}

// 5. yield* inside async function* (async gen, sync gen, array), capturing return value & forwarding next(v).
async function* innerAsync(): AsyncGenerator<string, number, number> {
  const x = yield await Promise.resolve("ax");
  const y = yield await Promise.resolve("ay");
  return x * 10 + y;
}
function* innerSync(): Generator<string, string> {
  yield "s1";
  return "sync-done";
}
async function* outerAsync(): AsyncGenerator<string, string, number> {
  const n: number = yield* innerAsync();
  return "res:" + n;
}
async function* outerSyncMix(): AsyncGenerator<string, string, undefined> {
  const s: string = yield* innerSync();
  yield* ["arr1", "arr2"];
  return s;
}

async function testYieldStar(): Promise<void> {
  const g = outerAsync();
  console.log("ys1:", await g.next());
  console.log("ys2:", await g.next(2));
  console.log("ys3:", await g.next(5));
  const m = outerSyncMix();
  console.log("ym1:", await m.next());
  console.log("ym2:", await m.next());
  console.log("ym3:", await m.next());
  console.log("ym4:", await m.next());
}

// 6. try / catch / finally across await and yield, and uncaught error rejecting next().
async function* errorFlow(): AsyncGenerator<string> {
  try {
    yield "before";
    await Promise.reject<void>(new Error("inner-err"));
  } catch (e) {
    yield "caught:" + (e as Error).message;
  } finally {
    yield await Promise.resolve("finally");
  }
}

async function* uncaughtAsync(): AsyncGenerator<number> {
  yield 1;
  throw new Error("async-boom");
}

async function testErrors(): Promise<void> {
  const xs: string[] = [];
  for await (const s of errorFlow()) xs.push(s);
  console.log("err-flow:", xs);
  const g = uncaughtAsync();
  console.log("ua1:", await g.next());
  try {
    await g.next();
  } catch (e) {
    console.log("ua-caught:", (e as Error).message);
  }
  console.log("ua-after:", await g.next());
}

// 7. Queued concurrent next() calls match JS/Node ordering.
async function* queuedGen(): AsyncGenerator<number, string> {
  console.log("q:start");
  yield 1;
  console.log("q:middle");
  return "end";
}

async function testQueued(): Promise<void> {
  const it = queuedGen();
  console.log("q:created");
  const p1 = it.next();
  console.log("q:after1");
  const p2 = it.next();
  console.log("q:after2");
  const rs = await Promise.all([p1, p2]);
  console.log("q:results", rs);
}

// 8. Loop variables captured by closures across await and yield.
async function* captureLoop(): AsyncGenerator<() => number> {
  for (let i = 0; i < 3; i++) {
    const k = await Promise.resolve(i * 10);
    yield () => i + k;
  }
}

async function testCapture(): Promise<void> {
  const fns: (() => number)[] = [];
  for await (const f of captureLoop()) {
    fns.push(f);
  }
  console.log("capture:", fns.map((f) => f()));
}

// Top-level await and top-level for await.
await testBasic();
await testNextReturn();
await testForms();
await testForAwaitSync();
await testYieldStar();
await testErrors();
await testQueued();
await testCapture();

const topOut: number[] = [];
for await (const v of rangeAsync(3)) {
  topOut.push(v);
}
console.log("top-for-await:", topOut);
export {};
