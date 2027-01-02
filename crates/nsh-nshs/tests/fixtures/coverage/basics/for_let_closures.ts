const fs: (() => number)[] = [];
for (let i = 0; i < 3; i++) fs.push(() => i);
console.log(fs.map((f) => f()).join(","));
const gs: (() => string)[] = [];
let j = 10;
for (let i = 0; i < 4; i++, j--) {
  if (i === 1) continue;
  gs.push(() => i + ":" + j);
  i += 0;
}
console.log(gs.map((g) => g()).join(","));
const hs: (() => number)[] = [];
for (let k = 0; k < 3; ) {
  hs.push(() => k);
  k++;
}
console.log(hs.map((h) => h()).join(","));
let total = 0;
for (let i = 0; i < 5; i++) { const inc = () => { i++; total += i; }; inc(); }
console.log(total);
