// Reading out of range gives `undefined` and proves nothing about the index:
// a later access of the same index is still checked.
const empty: number[] = [];
empty[0] += 1;
console.log(empty.length, empty[0]);

function bump(xs: number[], i: number): void {
  xs[i] += 1;
}
const two: number[] = [1, 2];
bump(two, 5);
bump(two, 1);
console.log(two.length, two[1], two[2], two[5]);

function twice(xs: string[], i: number): string {
  const p = xs[i];
  const q = xs[i];
  return String(p) + " " + String(q);
}
console.log(twice(["a"], 0), twice(["a"], 1), twice(["a"], -1), twice(["a"], 0.5));

// (2 ** 32, which is 0 in 32 bits.)
function large(xs: number[], k: number): string {
  const i = (k & 2047) * 4194304;
  const p = xs[i];
  const q = xs[i];
  return String(p) + " " + String(q);
}
console.log(large([1, 2], 1024), large([1, 2], 0));

// An index that is not a whole number.
function halves(a: number[]): number {
  let s = 0;
  for (let x = 0; x < a.length; x += 0.5) {
    const v = a[x];
    s += v === undefined ? 100 : v;
  }
  return s;
}
console.log(halves([1, 2, 3]));
function inRange(a: number[], x: number): string {
  return 0 <= x && x < a.length ? String(a[x]) : "out";
}
console.log(inRange([1, 2], 1), inRange([1, 2], 1.5), inRange([1, 2], 2));

// A getter that shrinks the array between the check and the access.
const list: string[] = ["a", "b", "c"];
const shrink: any = {
  get now() {
    list.length = 0;
    return 1;
  },
};
function shrinking(xs: string[], o: any): string {
  let s = "";
  for (let i = 0; i < xs.length; i++) {
    const n = o.now;
    s += String(xs[i]) + String(n) + ";";
  }
  return s;
}
console.log(shrinking(list, shrink));
