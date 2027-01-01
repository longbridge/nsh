// A readonly field named like a prelude accessor (`Map.size`) is assigned
// in its constructor through `this`.
class Bag {
  readonly size: number;
  constructor(n: number) {
    this.size = n;
  }
}
print("" + new Bag(3).size);
