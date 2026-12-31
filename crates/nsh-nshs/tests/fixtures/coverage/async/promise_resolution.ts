// Promises that resolve with promises.
export {};
const log: string[] = [];
async function run(name: string, f: (t: () => void) => Promise<void>) {
  let n = 0;
  let on = true;
  (async () => {
    while (on) {
      await null;
      n++;
    }
  })();
  await f(() => log.push(name + ":" + n));
  on = false;
  await null;
  await null;
  await null;
}
await run("allSettled", async (t) => {
  await Promise.allSettled([Promise.resolve(1), Promise.reject(new Error("x"))]);
  t();
});
await run("all", async (t) => {
  await Promise.all([1, Promise.resolve(2)]);
  t();
});
await run("catch", async (t) => {
  await Promise.resolve(1).catch((e) => 3);
  t();
});
await run("finally", async (t) => {
  await Promise.resolve(1).finally(() => {});
  t();
});
await run("thenRetProm", async (t) => {
  await Promise.resolve(1).then(() => Promise.resolve(2));
  t();
});
await run("asyncRet", async (t) => {
  await (async () => 2)();
  t();
});
await run("race", async (t) => {
  await Promise.race([Promise.resolve(1), 2]);
  t();
});
await run("any", async (t) => {
  await Promise.any([Promise.resolve(1), 2]);
  t();
});
console.log(log.join("\n"));
{
  await run("resolveProm", async (t) => {
    await new Promise<number>((r) => r(Promise.resolve(1)));
    t();
  });
  const slow = new Promise<string>((ok) => setTimeout(() => ok("late"), 5));
  const p = new Promise<string>((ok, no) => {
    ok(slow);
    no(new Error("no"));
    ok("other");
  });
  console.log(await p, log[log.length - 1]);
  const { promise, resolve } = Promise.withResolvers<number>();
  resolve(Promise.resolve(8));
  console.log(await promise);
  try {
    await new Promise<number>((ok) => ok(Promise.reject(new Error("inner"))));
  } catch (e) {
    console.log((e as Error).message);
  }
  let done = false;
  await Promise.resolve(1).finally(async () => {
    await new Promise<void>((r) => setTimeout(r, 3));
    done = true;
  });
  console.log(done);
  try {
    await Promise.resolve(1).finally(async () => {
      throw new Error("f");
    });
  } catch (e) {
    console.log((e as Error).message);
  }
  try {
    await Promise.reject(new Error("orig")).finally(() => 3);
  } catch (e) {
    console.log((e as Error).message);
  }
  console.log(await Promise.resolve(4).finally(() => {}));
  const w: Promise<void> = new Promise((ok) => setTimeout(ok, 1));
  await w;
  const u = await new Promise<unknown>((ok) => ok(Promise.resolve("u")));
  console.log(u);
  const waiters: ((v: number) => void)[] = [];
  const wp = new Promise<number>((ok) => {
    waiters.push(ok);
  });
  waiters[0](3);
  console.log(await wp);
}
