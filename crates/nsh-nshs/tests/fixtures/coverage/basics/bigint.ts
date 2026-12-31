// bigint.

const big = 2n ** 100n;
print("" + big);
const f = (n: bigint): bigint => {
  let r = 1n;
  for (let i = 1n; i <= n; i += 1n) r *= i;
  return r;
};
print(`30! = ${f(30n)}`);
const a = 123456789012345678901234567890n;
const b = -987654321098765432109n;
print("" + (a + b) + " " + (a - b) + " " + a * b);
print("" + a / b + " " + a % b + " " + (-a) / 7n + " " + (-a) % 7n);
print("" + (a > b) + " " + (b < 0n) + " " + (a === 123456789012345678901234567890n) + " " + (a !== a));
print("" + (1n << 70n) + " " + (-1000n >> 3n) + " " + (1000n >> 3n));
print(typeof a + " " + Number(2n ** 53n) + " " + BigInt(1e15) + " " + BigInt("-42"));
let c: bigint = 0n;
c -= 5n;
print(c.toString());
try {
  print("" + 1n / 0n);
} catch (e) {
  print(e.name + ": " + e.message);
}
