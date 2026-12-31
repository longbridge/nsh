async function d<T>(v: T): Promise<T> {
  return v;
}
class User {
  constructor(public name: string) {}
}
class Counter {
  n = 0;
  async bump(by: number): Promise<number> {
    this.n += await d(by);
    return this.n;
  }
  *items(): Generator<string> {
    for (let i = 0; i < this.n; i++) yield `item${i}`;
  }
}
function find(ok: boolean): User | null {
  return ok ? new User("ann") : null;
}
async function narrowing(): Promise<void> {
  const u = find(true);
  if (u) {
    await d(0);
    console.log("narrow", u.name);
  }
  let v: string | undefined = await d<string | undefined>("v");
  if (v !== undefined) {
    const w = await d(v.length);
    console.log("len", w, v.toUpperCase());
  }
}
function log(...xs: number[]): number {
  console.log("args", xs.join(","));
  return xs.length;
}
async function order(): Promise<void> {
  let i = 0;
  const r = log(i++, await d(i++), i++);
  console.log("r", r, i);
  const o = { a: await d(1), b: i, c: `t${await d("x")}${i}` };
  console.log(o.a, o.b, o.c);
  const arr = [0, 0, 0];
  let k = 0;
  arr[k++] = await d(5);
  arr[k] += await d(7);
  console.log(arr.join(","), k);
  let s = "s";
  s += await d("!");
  console.log(s);
  const q = (await d<number | null>(null)) ?? (await d(42));
  console.log("q", q);
  const z = (await d(0)) || (await d(9));
  console.log("z", z);
}
async function closures(): Promise<void> {
  const fs: (() => number)[] = [];
  for (let i = 0; i < 3; i++) {
    const v = await d(i * 10);
    fs.push(() => v + i);
  }
  console.log(fs.map((f) => f()).join(","));
  let shared = 1;
  const inc = async (): Promise<void> => {
    shared += await d(1);
  };
  await inc();
  await inc();
  console.log("shared", shared);
}
async function thrower(): Promise<number> {
  await d(0);
  throw new Error("bad");
}
async function catcher(): Promise<void> {
  try {
    await thrower();
  } catch (e) {
    console.log("caught", (e as Error).message);
  }
  const r = await thrower().catch((e: Error) => -1);
  console.log("r", r);
}
function* gen2(n: number): Generator<number> {
  function sq(x: number): number {
    return x * x;
  }
  outer: for (let i = 0; i < n; i++) {
    switch (i % 3) {
      case 0:
        yield sq(i);
        break;
      case 1:
        for (let j = 0; j < 3; j++) {
          if (j == 2) continue outer;
          yield 100 + j;
        }
        break;
      default:
        if (i > 4) return;
        yield -i;
    }
  }
}
function* gen3(): Generator<string> {
  const o: Record<string, number> = { a: 1, b: 2 };
  for (const k in o) {
    try {
      yield k;
      if (k == "b") throw new Error("in gen");
    } catch (e) {
      yield "caught " + (e as Error).message;
    }
  }
}
async function main(): Promise<void> {
  const c = new Counter();
  console.log(await c.bump(2), await c.bump(1));
  for (const s of c.items()) console.log(s);
  await narrowing();
  await order();
  await closures();
  await catcher();
  console.log([...gen2(8)].join(","));
  for (const s of gen3()) console.log(s);
}
main().then(() => main2());

// ----- finally -----
async function a1(): Promise<number> {
  try {
    await d(1);
    return 10;
  } finally {
    console.log("fin1", await d(2));
  }
}
async function a2(): Promise<string> {
  for (let i = 0; i < 5; i++) {
    try {
      if (i == 1) continue;
      if (i == 3) break;
      await d(i);
      console.log("body", i);
    } catch (e) {
      console.log("never");
    } finally {
      await d(0);
      console.log("fin", i);
    }
  }
  try {
    try {
      await d(1);
      throw new Error("inner");
    } finally {
      console.log("inner fin");
      await d(1);
    }
  } catch (e) {
    console.log("outer caught", (e as Error).message);
  } finally {
    console.log("outer fin");
  }
  try {
    throw new Error("x");
  } catch (e) {
    await d(1);
    return "from catch";
  } finally {
    console.log("fin after catch");
  }
}
function* g(): Generator<number> {
  try {
    yield 1;
    yield 2;
  } finally {
    console.log("gen fin");
  }
  yield 3;
}
async function main2(): Promise<void> {
  console.log(await a1());
  console.log(await a2());
  for (const x of g()) console.log("g", x);
}

