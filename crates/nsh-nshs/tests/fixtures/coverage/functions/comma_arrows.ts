// `(x) => (a, value)`: typed as `(x) => value`, by what expects it.
let n = 0;
const entries = new Map([1, 2].map((v) => (n++, [v, `v${v}`])));
console.log(entries.get(2), n);
const align = (b: boolean) => (n++, b ? "left" : "right");
const side: "left" | "right" = align(true);
console.log(side, n);
const some = [1, null, 3].filter((v) => (n++, v !== null)).map((v) => v + 1);
console.log(some, n);
const record = Object.fromEntries(["a", "b"].map((k) => (n++, [k, [n]]))) as Record<string, number[]>;
console.log(record);
