// A read of a reference field in a loop that runs no times does not throw
// (it is not moved out of the loop: it may fail).
class A {
  s: string;
  n: number;
  constructor(k: number) {
    this.n = this.count(k);
    this.s = "abc";
  }
  count(k: number): number {
    let n = 0;
    for (let i = 0; i < k; i++) {
      n += this.s.length;
    }
    return n;
  }
}
console.log(new A(0).n, new A(0).count(3));
