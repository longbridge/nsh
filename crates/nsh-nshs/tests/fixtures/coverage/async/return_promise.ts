// A promise returned from an async function gives its value.
function later<T>(ms: number, v: T): Promise<T> {
  return new Promise((resolve) => setTimeout(() => resolve(v), ms));
}
async function count(): Promise<number> {
  return later(5, 3);
}
async function chained(): Promise<string> {
  if (Math.random() > 2) return "x";
  return later(1, "late");
}
async function main(): Promise<void> {
  console.log(await count(), await chained());
}
main();
