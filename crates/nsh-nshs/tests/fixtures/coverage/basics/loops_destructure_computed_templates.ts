// Batch 7: for...of/for...in existing var targets, tuple rest destructuring &
// index assignment, dict rest & spread, computed keys (const/enum/symbol/dynamic),
// tagged templates (strings.raw & type args), optional chaining on private fields.

// 1. for...of and for...in assigning to existing outer variables & destructuring
let last = 0;
let sum = 0;
for (last of [10, 20, 30]) {
  sum += last;
}
print("forof:" + sum + ":" + last);

let pA = "";
let pB = 0;
const pairs: [string, number][] = [["x", 1], ["y", 2]];
let pairOut = "";
for ([pA, pB] of pairs) {
  pairOut += pA + pB + ";";
}
print("forof-dest:" + pairOut + pA + pB);

let lastKey = "";
const obj = { a: 1, b: 2 };
const keys: string[] = [];
for (lastKey in obj) {
  keys.push(lastKey);
}
print("forin:" + keys.join(",") + ":" + lastKey);

// 2. Tuple rest destructuring & tuple index assignment
const tup: [string, number, boolean, string] = ["first", 10, true, "end"];
const [head, ...tail] = tup;
print("tuprest:" + head + "|" + tail[0] + ":" + tail[1] + ":" + tail[2]);
const [a0, a1, a2, a3, ...emptyTail] = tup;
print("tupempty:" + a0 + ":" + a3 + ":" + emptyTail.length);

tup[0] = "updated";
tup[1] += 5;
print("tupassign:" + tup[0] + ":" + tup[1]);

// 3. Dict rest destructuring & dict spread
const dict: Record<string, number> = { a: 1, b: 2, c: 3, d: 4 };
const { a, c, ...restDict } = dict;
print("dictrest:" + a + ":" + c + ":" + Object.keys(restDict).sort().join(",") + ":" + restDict["b"] + ":" + restDict["d"]);

const merged: Record<string, number> = { ...dict, b: 20, e: 5 };
print("dictspread:" + merged["a"] + ":" + merged["b"] + ":" + merged["e"]);

// 4. Computed property names: const string, enum, Symbol, dynamic dict key
const KEY = "score";
enum Tag {
  Primary = "primary",
  Secondary = "secondary",
}
const SYM = Symbol("secret");

const computed = {
  [KEY]: 100,
  [Tag.Primary]: "gold",
  [Tag.Secondary]: "silver",
  [SYM]: 42,
};
computed[KEY] += 50;
computed[SYM] = 99;
print("computed:" + computed.score + ":" + computed[KEY] + ":" + computed[Tag.Primary] + ":" + computed[SYM]);

const dynKey = "dynamic_" + 1;
const dynDict: Record<string, number> = { [dynKey]: 77, base: 1 };
print("dyndict:" + dynDict[dynKey] + ":" + dynDict["base"]);

// 5. Tagged templates: TemplateStringsArray (`strings.raw`) & type arguments
function inspectRaw<T>(strings: TemplateStringsArray, val: T): string {
  return "cooked=" + strings[0].length + "|raw=" + strings.raw[0] + "|tail=" + strings.raw[1] + "|val=" + val;
}
print(inspectRaw<number>`a\nb${42}c\td`);

function plainTag(strings: string[], n: number): string {
  return strings.join("|") + ":" + n;
}
print(plainTag`hi ${7} bye`);

// 6. Optional chaining on private fields & methods
class Secret {
  #val: number;
  constructor(v: number) {
    this.#val = v;
  }
  #double(): number {
    return this.#val * 2;
  }
  static read(s: Secret | null): string {
    const a = s?.#val;
    const b = s?.#double();
    return a + ":" + b;
  }
}
print("privopt:" + Secret.read(new Secret(21)) + "|" + Secret.read(null));
