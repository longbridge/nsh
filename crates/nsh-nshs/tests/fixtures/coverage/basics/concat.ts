// Numbers and booleans formatted inside string concatenation.

const i: number = -2147483648;
const j: number = 2147483647;
const k: number = -9007199254740993;
const u: number = 255;
const f: number = 1.5;
const b = true;
print("int32 bounds: " + i + " " + j + " " + 0 + " " + -7);
print("large: " + k + " " + 0);
print("byte: " + u);
print("fractions: " + f + " " + 0.1 + " " + -0.0);
print("bool: " + b + " " + !b);
const nums: number[] = [0, -0, 1, -1, 0.5, 1e21, 123456789012345680000, 9007199254740992, 1 / 3, NaN, 1 / 0, -1 / 0, 1e-7, 2.5e-5];
for (const n of nums) {
  print("" + n + "|" + `${n}`);
}

// Compound assignment and templates.
let s = "x";
s += 1;
s += 2.5;
s += false;
print(s);
const t = `${i}/${k}/${f}/${b}/${u}`;
print(t);

// More operands than one concatenation formats itself.
const a: number = 1;
print("" + a + a + a + a + a + a + a + a + a + a + a + a + a + a + a + a + a + a + a + a + "!");

// Numbers and strings mixed in a loop.
let line = "";
for (let n: number = 0; n < 5; n++) {
  line = line + n + ",";
}
print(line);
