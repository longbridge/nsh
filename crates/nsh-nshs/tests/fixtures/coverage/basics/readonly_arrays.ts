// readonly arrays: read like arrays; covariant in references (Dog[] as readonly Animal[]).
class Animal { constructor(public name: string) {} }
class Dog extends Animal { bark(): string { return "woof"; } }
function names(xs: readonly Animal[]): string {
  let s = "";
  for (const x of xs) s += x.name;
  return s + xs.length + xs[0].name + xs.map((a) => a.name).join("-") + xs.slice(1).length + xs.indexOf(xs[0]) + xs.includes(xs[0]);
}
const dogs: Dog[] = [new Dog("a"), new Dog("b")];
console.log(names(dogs));
const ro: readonly Dog[] = dogs;
console.log(names(ro), ro.filter((d) => d.name === "b").length, ro.at(-1)!.bark(), [...ro].length);
function sum(xs: readonly number[]): number { return xs.reduce((a, b) => a + b, 0); }
console.log(sum([1, 2, 3]), sum(new Array<number>(2).fill(4)));
const strs: readonly (string | undefined)[] = ["x", undefined];
const lits: readonly string[] = ["a", "b"] as ("a" | "b")[];
console.log(strs.length, lits.join(""));
function first<T>(xs: readonly T[]): T { return xs[0]; }
console.log(first(dogs).bark(), first(ro).name, first([1, 2]));
