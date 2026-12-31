// bigint operators on elements, fields and accessors (the operators are
// methods of the prelude's bigint class).

const arr = [1n, 2n, 3n];
let calls = 0;
function at(i: number): number {
  calls++;
  return i;
}
arr[at(0)]++;
arr[at(1)] += 5n;
const old = arr[at(2)]--;
print(`${arr.join(",")} ${old} calls=${calls}`);

class Counter {
  n: bigint = 10n;
  private _v: bigint = 1n;
  get v(): bigint {
    return this._v;
  }
  set v(x: bigint) {
    this._v = x;
  }
}
const c = new Counter();
c.n *= 3n;
++c.n;
c.v++;
c.v **= 10n;
print(`${c.n} ${c.v}`);

let x = 7n;
const y = x++;
const z = --x;
x <<= 2n;
x |= 1n;
x ^= 3n;
x &= 0xffn;
print(`${x} ${y} ${z} ${-x} ${~x}`);
print(`${x < 30n} ${x <= 26n} ${x > 26n} ${x >= 27n} ${x === 26n} ${x !== 26n}`);
