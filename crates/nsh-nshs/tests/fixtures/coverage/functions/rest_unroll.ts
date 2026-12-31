// Calls with a fixed number of arguments to functions whose rest parameter
// is only iterated (and read as `.length`) use a version per argument count.

function sum(...xs: number[]): number {
  let s = 0;
  for (const x of xs) s += x;
  return s;
}

function describe(tag: string, ...xs: number[]): string {
  let r = tag + ":" + xs.length;
  outer: for (const x of xs) {
    if (x < 0) continue;
    if (x > 100) break outer;
    for (let i = 0; i < 2; i++) {
      if (i == 1) break;
      r += "," + x;
    }
    switch (x) {
      case 5:
        r += "!";
        break;
      case 7:
        continue;
    }
    r += ";";
  }
  return r;
}

function lets(...xs: string[]): string {
  let out = "";
  for (let s of xs) {
    s = s.toUpperCase();
    out += s;
  }
  for (const s of xs) out += s.length;
  return out;
}

function tryLoop(...xs: number[]): string {
  let r = "";
  for (const x of xs) {
    try {
      if (x === 2) continue;
      if (x === 4) break;
      r += x;
    } finally {
      r += ".";
    }
  }
  return r;
}

// Not unrolled: the rest array escapes.
function keep(...xs: number[]): number[] {
  return xs;
}

console.log(sum(), sum(1), sum(1, 2, 3), sum(1, 2, 3, 4, 5, 6, 7, 8, 9, 10));
console.log(describe("t"), describe("t", 1, -2, 5, 7, 200, 9));
console.log(lets(), lets("a", "bc"));
console.log(tryLoop(1, 2, 3, 4, 5));
const arr = [1, 2, 3];
console.log(sum(...arr), sum(0, ...arr));
const f = sum;
console.log(f(4, 5), [1, 2].map((x) => sum(x, x)).join());
console.log(keep(1, 2).length);
console.log(Math.min(), Math.max(), Math.max(1, NaN), Math.hypot(3, 4), Math.hypot(-3));
console.log(Object.is(Math.min(-0, 0), -0), Object.is(Math.max(-0), -0), Math.min(3, 1, 2));
