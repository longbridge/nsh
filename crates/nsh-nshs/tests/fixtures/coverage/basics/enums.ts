// Enums, object-literal methods, literal keys and export lists.

enum Color {
  Red,
  Green,
  Blue = 10,
  Purple,
}
const enum Flags {
  None = 0,
  A = 1 << 0,
  B = 1 << 1,
  AB = A | B,
  Neg = -1,
  Big = Flags.AB * 100,
}
enum Dir {
  Up = "UP",
  Down = "DOWN",
}

function colorName(c: Color): string {
  switch (c) {
    case Color.Red:
      return "red";
    case Color.Green:
      return "green";
    default:
      return "other " + c;
  }
}
print(colorName(Color.Red) + " " + colorName(Color.Green) + " " + colorName(Color.Purple));
print("" + Color.Blue + " " + Flags.AB + " " + Flags.Neg + " " + Flags.Big);
let d: Dir = Dir.Up;
if (d === Dir.Up) print("up " + d);
d = Dir.Down;
print(d);
const counts: Record<string, number> = {};
counts[Dir.Up] = 1;
print("" + counts["UP"]);
let mask = Flags.None;
mask |= Flags.B;
print("" + ((mask & Flags.B) !== 0) + " " + ((mask & Flags.A) !== 0));

interface Calc {
  base: number;
  add(x: number): number;
}
const calc: Calc = {
  base: 1,
  add(x: number): number {
    return x + 100;
  },
};
print("" + calc.add(5) + " " + calc.base);

interface Odd {
  "first-name": string;

}
const odd: Odd = { "first-name": "Ann" };
print(odd["first-name"]);

function helper(): number {
  return 42;
}
class Thing {}
export { helper, Thing };
export const answer = helper();
export default function main(): void {
  print("main " + answer);
}
main();

const plain = {
  twice(x: number): number {
    return x * 2;
  },
};
print("" + plain.twice(21));
