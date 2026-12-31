// Dictionaries: `Record<string, T>` and index signatures.

const counts: Record<string, number> = {};
const words = ["b", "a", "b", "c", "b", "a"];
for (const w of words) {
  counts[w] = (counts[w] ?? 0) + 1;
}
const keys = Object.keys(counts);
let line = "";
for (const k of keys) {
  line += k + "=" + counts[k] + " ";
}
print(line + keys.length);

const ages: { [name: string]: number } = { ann: 31, bob: 27 };
ages.cy = 40;
ages["bob"] = 28;
// (A missing entry: `undefined` where it is expected, else a `TypeError`.)
print("" + ages.ann + " " + ages["bob"] + " " + ages.cy + " " + (ages.zed ?? "undefined"));
print("" + ("ann" in ages) + " " + ("zed" in ages) + " " + delete ages.ann + " " + ("ann" in ages));
print("" + delete ages["nobody"] + " " + Object.keys(ages).length);
const a: number | undefined = ages.ann;
print(a === undefined ? "ann is gone" : "ann is " + a);

// Values keep their types: strings, objects, booleans.
class Item {
  constructor(public name: string) {}
}
const items: Record<string, Item> = { x: new Item("first") };
items.y = new Item("second");
const y = items.y;
print(y === undefined ? "none" : y.name);
const flags: Record<string, boolean> = { on: true, off: false };
print("" + flags.on + " " + flags.off + " " + (flags.other ?? "undefined"));

// Many entries: growth, deletes and garbage.
const big: Record<string, number> = {};
for (let i: number = 0; i < 1000; i++) {
  big["k" + i] = i;
  if (i % 3 == 0) {
    delete big["k" + (i / 2)];
  }
}
let sum: number = 0;
for (const k of Object.keys(big)) {
  sum += big[k] ?? 0;
}
print("" + Object.keys(big).length + " " + sum + " " + big.k999 + " " + (big.k0 ?? "undefined"));
print("" + big.k0);
