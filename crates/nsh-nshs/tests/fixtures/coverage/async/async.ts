// Promises, async functions and async methods.

const p = new Promise<number>((resolve, reject) => {
  resolve(41);
});
p.then((v: number): number => v + 1).then((v: number): void => print("then " + v));
const q = Promise.reject<string>(new RangeError("nope"));
q.catch((e: Error): string => "recovered " + e.message).then((s: string): void => print(s));
const manual = new Promise<string>();
manual.then((s: string): void => print("manual " + s));
print("sync first");
manual.fulfill("later");
Promise.resolve(1).finally((): void => print("finally"));

function delay(v: number): Promise<number> {
  const p = new Promise<number>();
  Promise.resolve(0).then((x: number): void => p.fulfill(v));
  return p;
}
async function add(a: number, b: number): Promise<number> {
  const x = await delay(a);
  const y = await delay(b);
  return x + y;
}
async function sum(n: number): Promise<number> {
  let total = 0;
  for (let i = 1; i <= n; i++) {
    total += await add(i, 0);
  }
  return total;
}
async function failing(): Promise<string> {
  await delay(1);
  throw new RangeError("bad");
}
async function guarded(): Promise<void> {
  try {
    const s = await failing();
    print("not here " + s);
  } catch (e) {
    print("caught " + e.message);
  }
  print("after");
}
async function main(): Promise<void> {
  print("start");
  const r = await add(1, 2);
  print("add " + r);
  print("sum " + (await sum(4)));
  await guarded();
  const v = await 5;
  print("plain " + v);
}
main().then((x: undefined): void => print("done"));
print("sync end");

class Account {
  private log: string[] = [];
  constructor(private balance: number) {}
  async deposit(n: number): Promise<number> {
    await Promise.resolve(0);
    this.balance += n;
    this.log.push("+" + n);
    return this.balance;
  }
  static async open(n: number): Promise<Account> {
    await Promise.resolve(0);
    return new Account(n);
  }
  *entries(): Generator<string> {
    for (const e of this.log) yield e;
    yield "=" + this.balance;
  }
}
async function run(): Promise<void> {
  const a = await Account.open(10);
  await a.deposit(5);
  const b = await a.deposit(7);
  print("balance " + b);
  let s = "";
  for (const e of a.entries()) s += e + " ";
  print(s);
}
run();
