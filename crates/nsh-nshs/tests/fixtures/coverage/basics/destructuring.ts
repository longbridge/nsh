// Destructuring and spread.

const [a, b, c = 30] = [10, 20];
print("" + a + " " + b + " " + c);
const [first, , third, ...others] = ["p", "q", "r", "s", "t"];
print(first + third + " " + others.length + others[0] + others[1]);

interface Point {
  x: number;
  y: number;
  label?: string;
}
const pt: Point = { x: 1, y: 2 };
const { x, y: why, label = "none" } = pt;
print("" + x + " " + why + " " + label);
const { x: px, ...restOf } = pt;
print("" + px + " " + restOf.y);

// Nested patterns.
const grid: number[][] = [[1, 2], [3, 4]];
const [[g00, g01], [g10]] = grid;
print("" + g00 + g01 + g10);
class Line {
  constructor(
    public from: Point,
    public to: Point,
  ) {}
}
const { from: { x: fx }, to: { y: ty } } = new Line({ x: 5, y: 6 }, { x: 7, y: 8 });
print("" + fx + " " + ty);

// Swapping by assignment.
let m = 1;
let n = 2;
[m, n] = [n, m];
print("" + m + " " + n);
let ox = 0;
let oy = 0;
({ x: ox, y: oy } = pt);
print("" + ox + oy);

// Parameters, for...of, catch.
function dist({ x, y }: Point): number {
  return x * x + y * y;
}
print("" + dist({ x: 3, y: 4 }));
function head([h, ...t]: string[]): string {
  return h + "|" + t.length;
}
print(head(["a", "b", "c"]));
const pairs: string[][] = [["k1", "v1"], ["k2", "v2"]];
let joined = "";
for (const [k, v] of pairs) {
  joined += k + "=" + v + ";";
}
print(joined);
try {
  throw new RangeError("boom");
} catch ({ name, message }) {
  print(name + ":" + message);
}

// Spread.
const left: number[] = [1, 2];
const right: number[] = [5];
const all = [0, ...left, 3, ...right];
print("" + all.length + " " + all[1] + all[3] + all[4]);
const moved: Point = { ...pt, x: 9 };
print("" + moved.x + moved.y);

// Logical assignment.
let maybe: string | null = null;
maybe ??= "filled";
maybe ??= "ignored";
let flag = true;
flag &&= false;
print(maybe + " " + flag);

// Patterns in arrow function and constructor parameters.
const sum2 = ([p, q]: number[]): number => p + q;
const area = ({ x, y }: Point): number => x * y;
print("" + sum2([2, 3]) + " " + area({ x: 4, y: 5 }));
class Rect {
  w: number;
  h: number;
  constructor({ x, y }: Point) {
    this.w = x;
    this.h = y;
  }
}
const r = new Rect({ x: 6, y: 7 });
print("" + r.w * r.h);
