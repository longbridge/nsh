interface M { connect(a: string): string; sum(...n: number[]): number }
class Net implements M { host = "h"; connect(a: string): string { return this.host + a; } sum(...n: number[]): number { return n.length; } }
const m: M = { connect: (a) => "o" + a, sum: (...n) => n.reduce((a, b) => a + b, 0) };
const both: M[] = [m];
if (both.length > 5) both.push(new Net());
const f = both[0].connect;
console.log(f("x"), both[0].sum(1, 2, 3));
const { connect } = both[0]; console.log(connect("y"));
console.log(["a", "b"].map(both[0].connect).join());
