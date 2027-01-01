// Properties of any value assigned to functions and function declarations,
// Object.assign with a function.
function f(x: number) {
  return x + 1;
}
f.count = 5;
f.label = "l" + f.name;
f.nested = { a: 1 };
f.arr = [1, 2];
f.calc = Math.max(1, 2);
f.arrow = (s: string) => s + "!";
console.log(f(1), f.count, f.label, f.nested.a, f.arr.length, f.calc, f.arrow("a"));
f.count++;
console.log(f.count);
const g = (a: string) => a;
g.def = "dd";
g.other = g("zz");
console.log(g("1"), g.def, g.other);
interface W {
  (n: number): string;
  get(k: string): number;
  title: string;
}
const w: W = Object.assign((n: number) => "n" + n, {
  get(k: string) {
    return k.length;
  },
  title: "T",
});
console.log(w(1), w.get("abc"), w.title);
const w2 = Object.assign(f, { extra: 1 });
console.log(w2(1), w2.extra);
type FO = ((n: number) => number) & { tag: string };
const fo: FO = Object.assign((n: number) => n * 2, { tag: "t" });
console.log(fo(4), fo.tag);
export const Win = Object.assign((n: number) => n, {
  open(s: string) {
    return "open " + s;
  },
  get(i: number) {
    return i;
  },
});
console.log(Win(1), Win.open("a"), Win.get(4));
