// Internal integer optimization: functions whose parameters become loop
// counters or indices get an integer version; results must match f64
// semantics for every argument (integers, fractions, -0, NaN, large values).

function bsearch(a: number[], x: number, lo: number, hi: number): number {
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const v = a[mid];
    if (v < x) lo = mid + 1;
    else if (v > x) hi = mid - 1;
    else return mid;
  }
  return lo;
}

function quicksort(arr: number[], lo: number, hi: number): void {
  if (lo >= hi) return;
  const pivot = arr[(lo + hi) >> 1];
  let i = lo;
  let j = hi;
  while (i <= j) {
    while (arr[i] < pivot) i++;
    while (arr[j] > pivot) j--;
    if (i <= j) {
      const t = arr[i];
      arr[i] = arr[j];
      arr[j] = t;
      i++;
      j--;
    }
  }
  if (lo < j) quicksort(arr, lo, j);
  if (i < hi) quicksort(arr, i, hi);
}

// The parameter's own value stays observable (`-0`, fractions, size).
function sumFrom(a: number[], k: number, n: number): string {
  let t = 0;
  let i = k;
  while (n > 0) {
    t += a[i];
    i++;
    n--;
  }
  return `${t}/${1 / k}/${k}/${i}`;
}

function last(a: number[], start: number): number {
  let i = start;
  while (a[i] !== 0) i++;
  return i - start;
}

const a: number[] = [];
for (let i = 0; i < 300; i++) a.push(i * 3);
const out: string[] = [];
for (const lo of [0, 5, -0, 0.5, 1e10, -3, NaN, 2147483647]) {
  out.push(`${bsearch(a, 300, lo, 200)},${bsearch(a, 301, lo, 200)}`);
}
for (const hi of [299, 299.5, -1, NaN]) {
  out.push(`${bsearch(a, 897, 0, hi)}`);
}
console.log(out.join(" "));

const xs: number[] = [];
let seed = 7;
for (let i = 0; i < 1000; i++) {
  seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff;
  xs.push(seed % 1000);
}
const ys = xs.slice();
quicksort(xs, 0, xs.length - 1);
quicksort(ys, -0, 999);
let ok = true;
for (let i = 1; i < xs.length; i++) if (xs[i - 1] > xs[i] || xs[i] !== ys[i]) ok = false;
console.log(ok, xs[0], xs[500], xs[999]);

const b = [1, 2, 3, 4, 0, 5];
console.log(sumFrom(b, 0, 3), sumFrom(b, -0, 2), sumFrom(b, 1, 3), sumFrom(b, 2, 0));
console.log(last(b, 0), last(b, 2), last(b, -0));
