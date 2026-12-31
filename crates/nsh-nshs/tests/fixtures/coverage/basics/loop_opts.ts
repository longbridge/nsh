// Loop-invariant code motion and jump merging must respect exception
// edges and the values loops read.
function fail(): void {
  throw new RangeError("boom");
}

try {
  fail();
} catch (e) {
  console.log("caught");
}

let msgs: string[] = [];
for (let i = 0; i < 3; i++) {
  try {
    if (i === 1) fail();
    msgs.push("ok " + i);
  } catch (e) {
    const tag = "err";
    if (e instanceof Error) msgs.push(tag + " " + i + " " + e.message);
  }
}
console.log(msgs.join(", "));

class Box {
  constructor(public v: number) {}
}
const b = new Box(2);
let s = 0;
for (let i = 0; i < 5; i++) {
  s += b.v * 10 + i;
  if (i === 2) b.v = 3;
}
console.log(s);

const fa = new Float64Array(8);
for (let i = 0; i < fa.length; i++) fa[i] = i * 1.5;
let t = 0;
for (let i = 0; i < fa.length; i++) t += fa[i];
console.log(t);

let n = 0;
outer: for (let i = 0; i < 4; i++) {
  for (let j = 0; j < 4; j++) {
    if (j === i) continue outer;
    n += j;
  }
}
console.log(n);
