async function d(n: number): Promise<number> {
  return n * 3;
}
console.log("start");
const x = await d(2);
console.log("x", x);
let total = 0;
for (const i of [1, 2, 3]) {
  total += await d(i);
}
console.log("total", total);

const later = total > 10 && (await d(1)) > 0;
console.log("later", later);
export {};
