// Fields that are read before they are assigned are `undefined`, also when
// the object does not leave the function.
class P {
  n!: number;
  b!: boolean;
  m: number = 2;
}
function read(flag: boolean): string {
  const p = new P();
  if (flag) {
    return String(p.n) + " " + String(p.b);
  }
  return String(p.m);
}
console.log(read(true), read(false));

function maybe(flag: boolean): string {
  const p = new P();
  if (flag) p.n = 5;
  const n = p.n;
  return String(n === undefined) + " " + String(n);
}
console.log(maybe(true), maybe(false));

function loop(k: number): number {
  const p = new P();
  let s = 0;
  for (let i = 0; i < k; i++) {
    if (p.n === undefined) s += 100;
    p.n = i;
    s += p.n;
  }
  return s;
}
console.log(loop(3));
