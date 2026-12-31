// A field every path through the constructor assigns is initialized (as
// TypeScript's definite assignment): both branches of an `if`, or a branch
// that throws.
class R {
  a: string;
  b: number;
  constructor(from: R | null) {
    if (from !== null) {
      this.a = from.a;
      this.b = from.b + 1;
    } else {
      this.a = "x";
      this.b = 1;
    }
  }
}
class S {
  v: string;
  constructor(v: string | null) {
    if (v === null) {
      throw new Error("no value");
    } else {
      this.v = v;
    }
  }
}
const r = new R(new R(null));
console.log(r.a, r.b, new S("s").v);
