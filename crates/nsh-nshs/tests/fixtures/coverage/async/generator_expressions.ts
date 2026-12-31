// C7c: function* expressions, nested generators, next(v), generator return v.

// 1. Generator function expressions (explicit and inferred return type).
const seq = function* (n: number): Generator<number> {
  for (let i = 0; i < n; i++) yield i * 10;
};
console.log([...seq(4)]);

const makeGen: (start: number) => Generator<number> = function* (start) {
  yield start;
  yield start + 1;
};
console.log([...makeGen(5)]);

function collect<T>(mk: () => Generator<T>): T[] {
  return [...mk()];
}
console.log(
  collect<string>(function* () {
    yield "x";
    yield "y";
  }),
);

// Named recursive generator expression.
const countdown = function* go(n: number): Generator<number> {
  if (n <= 0) return;
  yield n;
  yield* go(n - 1);
};
console.log([...countdown(4)]);

// 2. Nested generator declarations (hoisted and capturing outer variables).
function withNested(scale: number): number[] {
  const out = [...hoisted(3)];
  function* hoisted(n: number): Generator<number> {
    for (let i = 0; i < n; i++) yield i * scale;
  }
  let bias = 1;
  function* biased(n: number): Generator<number> {
    for (let i = 0; i < n; i++) yield i * scale + bias;
  }
  for (const v of biased(2)) out.push(v);
  bias = 10;
  for (const v of biased(2)) out.push(v);
  return out;
}
console.log(withNested(5));

// Generator method in an object literal using `this`.
const obj = {
  base: 100,
  *items(n: number): Generator<number> {
    for (let i = 0; i < n; i++) yield this.base + i;
  },
};
console.log([...obj.items(3)]);

// 3. Passing values via next(v) and returning a value via return v.
function* accumulator(): Generator<number, string, number> {
  let sum = 0;
  const a: number = yield sum;
  sum += a;
  const b: number = yield sum;
  sum += b;
  return "total=" + sum;
}
const acc = accumulator();
console.log(acc.next());
console.log(acc.next(10));
console.log(acc.next(25));

// yield as a sub-expression with next(v).
function* exprYield(): Generator<string, number, number> {
  const r = (yield "first") * 10 + (yield "second");
  return r;
}
const ey = exprYield();
console.log(ey.next());
console.log(ey.next(3));
console.log(ey.next(7));

// Optional TNext (number | undefined) and nullable TNext (number | null).
function* optNext(): Generator<string, void, number | undefined> {
  const a = yield "a";
  const b = yield "b";
  const c = yield "c";
  console.log("opt:", a, b, c);
}
const og = optNext();
og.next();
og.next(42);
og.next();
og.next(undefined);

function* nullNext(): Generator<string, void, number | null> {
  const a = yield "p";
  const b = yield "q";
  console.log("null:", a, b);
}
const ng = nullNext();
ng.next();
ng.next(null);
ng.next(9);

// 4. Generator return v, narrowing on IteratorResult, and done value.
function* withReturn(): Generator<number, string> {
  yield 1;
  yield 2;
  return "finished";
}
const wr = withReturn();
for (let r = wr.next(); !r.done; r = wr.next()) {
  const n: number = r.value;
  console.log("yielded:", n);
}
const wr2 = withReturn();
let r2 = wr2.next();
while (!r2.done) {
  r2 = wr2.next();
}
const fin: string = r2.value;
console.log("returned:", fin);

// Unnarrowed .value read on IteratorResult.
const wr3 = withReturn();
console.log("direct:", wr3.next().value, wr3.next().value, wr3.next().value);

// Void generator ends with { value: undefined, done: true }.
function* simple(): Generator<number> {
  yield 7;
}
const sg = simple();
console.log(sg.next());
console.log(sg.next());
console.log(sg.next());

// return v through try / finally that also yields.
function* retFinally(): Generator<string, number> {
  try {
    yield "in-try";
    return 99;
  } finally {
    yield "in-finally";
  }
}
const rf = retFinally();
console.log(rf.next());
console.log(rf.next());
console.log(rf.next());

// 5. yield* capturing return value and forwarding next(v).
function* innerCalc(): Generator<string, number, number> {
  const x = yield "need-x";
  const y = yield "need-y";
  return x + y;
}
function* outerCalc(): Generator<string, string, number> {
  const total: number = yield* innerCalc();
  yield "got-" + total;
  return "done:" + total;
}
const oc = outerCalc();
console.log(oc.next());
console.log(oc.next(4));
console.log(oc.next(6));
console.log(oc.next(0));

// Bare yield in Generator<number | undefined>.
function* bareYield(): Generator<number | undefined> {
  yield 1;
  yield;
  yield 2;
}
console.log([...bareYield()]);

// Uncaught error marks generator done.
function* boom(): Generator<number> {
  yield 1;
  throw new Error("kaput");
}
const bg = boom();
console.log(bg.next());
try {
  bg.next();
} catch (e) {
  console.log("caught:", (e as Error).message);
}
console.log(bg.next());
