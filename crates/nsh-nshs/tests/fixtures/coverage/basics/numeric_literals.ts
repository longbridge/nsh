// Binary, octal and hex literals, numeric separators, and `**=`.

const bits = 0b1010;
const perm = 0o755;
const mask = 0xff_ff;
const big = 1_000_000;
const frac = 0.000_001;
print(bits + " " + perm + " " + mask + " " + big + " " + frac);
print(0b1111_0000 + " " + 0O17 + " " + 0B11 + " " + 0XAB);

const small: number = 0b0111_1111;
const neg: number = -0x10;
print(small + " " + neg);

let p = 2;
p **= 10;
let q = 3;
q **= 0.5;
print(p + " " + q.toFixed(4) + " " + (2 ** -2) + " " + (-2) ** 3 + " " + 2 ** 3 ** 2);
