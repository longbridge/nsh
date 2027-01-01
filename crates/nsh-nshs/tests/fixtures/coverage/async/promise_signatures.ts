// Promise combinators with the tsc signatures (tuples and arrays), `Awaited`,
// `instanceof` on a generic class and member access on a union of classes.
type A1 = Awaited<Promise<Promise<number>>>;
type A2 = Awaited<string>;
const a1: A1 = 1;
const a2: A2 = "s";

type Boxed<T> = { [P in keyof T]: T[P][] };
const boxed: Boxed<number[]> = [[1], [2, 3]];

class Box<T> {
  constructor(public v: T) {}
  show(): string { return "box:" + String(this.v); }
  get(): T { return this.v; }
  log(prefix: string): void { console.log(prefix, this.v); }
}

async function main(): Promise<void> {
  console.log(a1, a2, boxed.length, boxed[1][1]);
  const mixed = await Promise.all([Promise.resolve(1), "a", Promise.resolve(true)]);
  const m0: number = mixed[0];
  const m1: string = mixed[1];
  const m2: boolean = mixed[2];
  console.log(m0 + 1, m1, m2);
  const t: [Promise<number>, string] = [Promise.resolve(2), "b"];
  const fromTuple = await Promise.all(t);
  console.log(fromTuple[0] * 2, fromTuple[1]);
  const ps: Promise<number>[] = [Promise.resolve(3), Promise.resolve(4)];
  const arr = await Promise.all(ps);
  console.log(arr.length, arr[0] + arr[1]);
  const empty = await Promise.all([]);
  console.log(empty.length);
  const slow = new Promise<string>((res) => setTimeout(() => res("slow"), 20));
  const raced = await Promise.race([slow, Promise.resolve(7)]);
  console.log(raced);
  const anyOk = await Promise.any([Promise.reject<number>(new Error("x")), Promise.resolve("ok")]);
  console.log(anyOk);
  const settled = await Promise.allSettled([Promise.resolve(1), Promise.reject<string>(new Error("no"))]);
  const [s0, s1] = settled;
  console.log(s0.status === "fulfilled" ? "ok " + String(s0.value) : "err " + s0.reason.message);
  console.log(s1.status === "fulfilled" ? "ok " + s1.value : "err " + s1.reason.message);
  try {
    await Promise.all([Promise.resolve(1), Promise.reject<string>(new Error("boom"))]);
  } catch (e) {
    console.log("caught", e.message);
  }

  const xs: (Box<number> | Box<string> | number)[] = [new Box(1), new Box("a"), 3];
  for (const x of xs) {
    if (x instanceof Box) {
      console.log(x.show(), x.get(), x.v);
      x.log("p");
    } else {
      console.log("plain", x + 1);
    }
  }
}
main();
