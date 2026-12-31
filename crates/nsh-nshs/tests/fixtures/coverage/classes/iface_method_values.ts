// An interface method as a value is bound to its object.
interface Box { value: number; set(v: number): void; add(...xs: number[]): number }
class Impl implements Box {
  value = 0;
  set(v: number): void { this.value = v; }
  add(...xs: number[]): number { return xs.reduce((a, b) => a + b, this.value); }
}
const b: Box = new Impl();
const set = b.set;
[1, 2, 3].forEach(set);
const add = b.add;
console.log(b.value, add(1, 2));
Promise.resolve(9).then(b.set).then(() => console.log(b.value));
