// `+=` and `++` on a `let x!: T` variable captured by a closure.
function f(): string {
  let x!: number;
  let s!: string;
  const g = () => {
    x += 2;
    const a = x++;
    ++x;
    x -= 1;
    s += "b";
    return [a, x, s].join(",");
  };
  x = 1;
  s = "a";
  const r = g();
  x--;
  return r + " " + x;
}
console.log(f());
