function some2<T>(xs: T[], p: (v: T) => boolean): boolean;
function some2<T>(xs: T[], p: (v: T) => unknown): boolean;
function some2<T>(xs: T[], p: (v: T) => unknown): boolean {
  for (let i = 0; i < xs.length; i++) if (p(xs[i])) return true;
  return false;
}
const xs = [1, 2, 3, 4];
const pb = (x: number) => x > 3;
console.log(some2(xs, (x) => x > 3), some2(xs, (x) => x > 9), some2(xs, pb));
console.log(some2(xs, (x) => x > 2 ? { d: x } : null), some2(xs, (x) => x - x));
console.log(some2(["", "a"], (s) => s), some2([""], (s) => s));
