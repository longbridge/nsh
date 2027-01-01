// Async functions without a return type: `Promise<T>` is inferred.
async function twice(x: number) { await null; return x * 2; }
async function hello() { console.log("hello"); }

// Async arrow functions, function expressions and nested declarations.
const f = async (x: number) => x * 2;
const g = async (n: number): Promise<string> => {
  let acc = "";
  for (let i = 0; i < n; i++) {
    acc += String(await f(i));
  }
  return acc;
};

async function main() {
  const v = await twice(21);
  await hello();
  console.log(v);
  const k = 10;
  const h = async function named(m: number) {
    await null;
    return m + k;
  };
  console.log(await g(3), await h(5));
  async function inner() { return "inner"; }
  console.log(await inner());
  const cbs = [1, 2].map(async (x) => x + 1);
  // `await` in the body of `for...of` (the loop was dropped before C5a).
  for (const p of cbs) console.log(await p);
  const xs = [1, 2];
  for (const x of xs) { await null; console.log("item", x); }
  console.log("end");
}
f(2).then((v) => console.log("f", v));
main();
