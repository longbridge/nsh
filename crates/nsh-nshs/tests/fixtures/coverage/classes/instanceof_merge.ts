// After `if (o instanceof Sub) { ... }`, `o` is its declared class again
// (not `Base | Sub`), as in tsc: its properties can be written.
class Base {
  items: number[] = [1];
}
class Sub extends Base {
  extra: number = 2;
}
function reset(o: Base): number {
  if (o instanceof Sub) {
    o.extra = 0;
  }
  o.items = [];
  return o.items.length;
}
console.log(reset(new Sub()), reset(new Base()));
