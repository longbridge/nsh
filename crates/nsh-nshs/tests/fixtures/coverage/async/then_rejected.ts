// `then` with a rejection handler.
async function main(): Promise<void> {
  const a = await Promise.resolve(2).then((x) => x * 3);
  const b = await Promise.reject<number>(new Error("no")).then((x) => x * 3, (e) => -1);
  const c = await Promise.resolve("s").then((s) => s.length, () => 0);
  console.log(a, b, c);
}
main();
