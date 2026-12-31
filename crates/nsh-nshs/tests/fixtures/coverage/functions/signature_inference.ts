// Generator functions without a return type, and typeof of a parameter in
// the signature.
function f(a: string, b: typeof a): typeof a {
  return a + b;
}
console.log(f("x", "y"));
function f2<T>(a: T, b: typeof a) {
  return [a, b];
}
console.log(f2(1, 2));
const g = (o: { k: number }, k: typeof o.k) => o.k + k;
console.log(g({ k: 1 }, 2));
function* gen(n: number) {
  for (let i = 0; i < n; i++) yield i;
}
for (const x of gen(3)) console.log(x);
function* gen2() {
  yield 1;
  yield "a";
  return true;
}
const it = gen2();
console.log(it.next(), it.next(), it.next());
async function* ag() {
  yield 1;
  await null;
  yield 2;
}
const go = async () => {
  for await (const v of ag()) console.log("ag", v);
};
go();
const o = {
  *items() {
    yield "i";
    yield "j";
  },
};
console.log([...o.items()]);
class C {
  *[Symbol.iterator]() {
    yield 1;
    yield 2;
  }
}
console.log([...new C()]);
function* rec(n: number): Generator<number> {
  if (n > 0) {
    yield n;
    yield* rec(n - 1);
  }
}
console.log([...rec(3)]);
function* deleg() {
  yield* gen(2);
  const x = yield* inner();
  console.log("got", x);
}
function* inner() {
  yield 9;
  return "ret";
}
console.log([...deleg()]);
