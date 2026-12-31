// Omitting the argument to next(): the `yield` is `undefined`, as in
// JavaScript, held in the representation of `TNext`.

function* needNum(): Generator<number, void, number> {
  const x: number = yield 1;
  print("x = " + x);
  yield x * 2;
}

const g = needNum();
print("" + g.next().value);
print("" + g.next().value);
