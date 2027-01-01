// Async iteration, thenables and rejections.
export {};
async function* g() {
  yield 1;
  yield 2;
}
async function main() {
  for await (const x of g()) console.log(x);
  for await (const y of [Promise.resolve(3), 4]) console.log(y);
}
await main();
{
  function* g() {
    const r: number[] = [];
    r.push(yield 1);
    r.push(yield* h());
    return r;
  }
  function* h(): Generator<number, number, number> {
    const x = yield 2;
    return x * 2;
  }
  const it = g();
  console.log(it.next(), it.next(5), it.next(7), it.next());
}
for (const { a, b } of [{
  a: 1,
  b: 2
}]) console.log(a, b);
for (const [i, v] of ["x"].entries()) console.log(i, v);
const o = {
  *gm() {
    yield 1;
  },
  async *agm() {
    yield 2;
  }
};
console.log([...o.gm()]);
{
  async function* g() {
    for (let i = 0; i < 3; i++) {
      await null;
      yield i;
    }
  }
  await (async () => {
    let s = 0;
    for await (const v of g()) s += v;
    console.log(s);
    const r = await Promise.allSettled([Promise.resolve(1), Promise.reject(new Error("x"))]);
    console.log(r.map((x) => x.status === "fulfilled" ? x.value : (x.reason as Error).message));
    const { promise, resolve } = Promise.withResolvers<number>();
    setTimeout(() => resolve(4), 1);
    console.log(await promise);
  })();
}
{
  const p = Promise.resolve(3);
  const bad: Promise<number> = Promise.reject(new Error("x"));
  console.log(await bad.then(null, (e) => 4));
  console.log(await bad.then(undefined, () => 5));
  console.log(await p.then());
  const f: ((n: number) => string) | null = Math.random() > 2 ? null : (n) => "n" + n;
  console.log(await p.then(f));
  const g: ((n: number) => string) | undefined = Math.random() > 2 ? (n) => "n" + n : undefined;
  console.log(await p.then(g, null));
  console.log(await bad.catch(undefined).catch(() => 9), await p.finally(undefined));
}
{
  const t = { then(ok: (n: number) => void) {
    ok(7);
  } };
  console.log(await t + 1);
  class Q implements PromiseLike<number> {
    constructor(readonly n: number) {}
    then<
      A = number,
      B = never
    >(f?: ((v: number) => A | PromiseLike<A>) | null, _r?: ((e: unknown) => B | PromiseLike<B>) | null): PromiseLike<A | B> {
      return Promise.resolve(this.n).then(f) as any;
    }
  }
  console.log(await new Q(3));
  class Bad {
    then(_ok: (s: string) => void, fail: (e: Error) => void) {
      fail(new Error("no"));
    }
  }
  async function f() {
    try {
      return await new Bad();
    } catch (e) {
      return (e as Error).message;
    }
  }
  console.log(await f());
  const plain = { then: 5 };
  console.log(await plain);
}
{
  async function f(x: unknown): Promise<void> {
    if (x instanceof Promise) {
      const v = await (x as Promise<unknown>);
      console.log("p", v);
      const y = await x.then((q) => q);
      console.log(y);
    }
  }
  await f(Promise.resolve(3));
  await f(Promise.resolve("s"));
}
{
  const p = Promise.resolve(5).catch((e) => {
    throw e;
  });
  await p.then((v) => {
    const n: number = v;
    console.log(n + 1);
  });
  const q: Promise<number> = Promise.resolve(1).catch((e): never => {
    throw e;
  });
  await q.then(console.log);
}
