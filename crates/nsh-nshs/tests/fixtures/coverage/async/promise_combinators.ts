function delay(v: number, fail: boolean): Promise<number> {
  const p = new Promise<number>();
  Promise.resolve(0).then((x: number): number => {
    if (fail) p.fail(new Error("bad " + v)); else p.fulfill(v);
    return x;
  });
  return p;
}
async function main(): Promise<void> {
  const all = await Promise.all([delay(1, false), delay(2, false), Promise.resolve(3)]);
  console.log(all.join(","));
  try { await Promise.all([delay(1, false), delay(2, true)]); } catch (e) { console.log("all:", e.message); }
  console.log("race", await Promise.race([delay(7, false), Promise.resolve(8)]));
  console.log("any", await Promise.any([delay(1, true), delay(5, false)]));
  try { await Promise.any([delay(1, true), delay(2, true)]); } catch (e) {
    console.log(e.name, e.message, e instanceof AggregateError ? e.errors.length : -1);
  }
  const s = await Promise.allSettled([delay(1, false), delay(2, true)]);
  for (const r of s) console.log(r.status, r.status === "fulfilled" ? r.value : r.reason!.message);
  console.log((await Promise.all([])).length);
}
main();
