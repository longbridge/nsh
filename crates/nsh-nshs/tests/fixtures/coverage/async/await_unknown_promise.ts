// A promise reached through `unknown` or `any` (of any type argument):
// `await` and `Promise.resolve` follow it, as in JavaScript.
async function planets(): Promise<string[]> {
  return ["a", "b"];
}
async function num(): Promise<number> {
  return 5;
}
async function bad(): Promise<number> {
  throw new Error("boom");
}
async function follow(result: unknown): Promise<void> {
  try {
    const v: unknown = await result;
    console.log("got", v);
  } catch (e) {
    console.log("err", (e as Error).message);
  }
}
async function main(): Promise<void> {
  await follow(planets());
  await follow(num());
  await follow(3);
  await follow(bad());
  const a: any = planets();
  const v = await a;
  console.log("any", v);
  const r: unknown = num();
  if (r instanceof Promise) {
    const n = await Promise.resolve<unknown>(r as unknown);
    console.log("resolve", n);
  }
}
main();
