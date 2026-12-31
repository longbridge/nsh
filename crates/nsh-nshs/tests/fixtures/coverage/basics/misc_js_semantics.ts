// C7f: miscellaneous TS/JS compatibility fixes.

// 1. Inner block may shadow a parameter; parameter remains intact outside.
function shadowInBlock(n: number): number {
  let out = n;
  {
    const n = 100;
    out += n;
  }
  return out + n;
}
console.log(shadowInBlock(5));

// 2. Numeric literal property reads on objects & interfaces.
interface Indexed {
  0: string;
  1: number;
  label: string;
}
const item: Indexed = { 0: "zero", 1: 42, label: "ok" };
console.log(item[0], item[1], item.label);

// 3. `for...in` on arrays.
const arrKeys: string[] = [];
for (const k in [10, 20, 30]) {
  arrKeys.push(k);
}
console.log(arrKeys.join(","));

// 4. `Object.is`, `Object.hasOwn`, `Object.fromEntries`.
console.log(
  Object.is(NaN, NaN),
  Object.is(0, -0),
  Object.is(-0, -0),
  Object.is(1, 1),
  Object.is("x", "x"),
  Object.is("x", "y"),
);
const d: Record<string, number> = { a: 1, b: 2 };
console.log(Object.hasOwn(d, "a"), Object.hasOwn(d, "c"));
console.log(Object.hasOwn(item, "label"), Object.hasOwn(item, "missing"));
const dynKey = "label";
console.log(Object.hasOwn(item, dynKey));
const fromPairs = Object.fromEntries([
  ["x", 10],
  ["y", 20],
] as [string, number][]);
console.log(fromPairs["x"], fromPairs["y"]);
const m = new Map<string, string>();
m.set("k1", "v1");
m.set("k2", "v2");
const fromMap = Object.fromEntries(m);
console.log(fromMap["k1"], fromMap["k2"]);

// 5. String manipulation utility types.
type UpperRec = Record<Uppercase<"a" | "b">, number>;
const ur: UpperRec = { A: 1, B: 2 };
type CapRec = Record<Capitalize<"foo" | "bar">, string>;
const cr: CapRec = { Foo: "x", Bar: "y" };
type LowRec = Record<Lowercase<"HI">, boolean>;
const lr: LowRec = { hi: true };
type UncapRec = Record<Uncapitalize<"World">, number>;
const ucr: UncapRec = { world: 7 };
console.log(ur.A, ur.B, cr.Foo, cr.Bar, lr.hi, ucr.world);

// 6. `bigint` bitwise operators & `toString(radix)`.
console.log(5n & 3n, 5n | 3n, 5n ^ 3n, ~5n, ~0n, ~(-1n));
console.log((-5n) & 3n, (-5n) | 3n, (-5n) ^ 3n, (-5n) & (-3n), (-5n) | (-3n), (-5n) ^ (-3n));
const big1 = (1n << 80n) + 0xabcdef123456n;
const big2 = (1n << 80n) + 0xff00ff00ff00n;
console.log((big1 & big2).toString(16));
console.log((big1 | big2).toString(16));
console.log((big1 ^ big2).toString(16));
console.log((~big1).toString(16));
console.log((255n).toString(2), (255n).toString(16), (-255n).toString(16), (123456n).toString(36));

// 7. `Symbol.for` and `Symbol.keyFor`.
const s1: symbol = Symbol.for("shared");
const s2: symbol = Symbol.for("shared");
const s3: symbol = Symbol("shared");
console.log(s1 === s2, s1 === s3, Symbol.keyFor(s1), Symbol.keyFor(s3));

// 8. `Promise.prototype.then` unwrapping nested Promises.
async function testThenUnwrap(): Promise<void> {
  const p: Promise<number> = Promise.resolve(2)
    .then((x) => Promise.resolve(x + 3))
    .then((y) => Promise.resolve(y * 10))
    .then((z) => z + 1);
  console.log(await p);

  const caught = await Promise.resolve(1)
    .then((_) => Promise.reject<number>(new Error("inner boom")))
    .catch((e) => {
      console.log("caught:" + e.message);
      return -1;
    });
  console.log(caught);
}
await testThenUnwrap();
export {};
