// `Promise<any>` and `Promise<T>` convert to each other (as in TypeScript),
// and an `any` value converts to a promise of any type argument.
class Dirent {
  constructor(public name: string) {}
}
function host(): any {
  return Promise.resolve([new Dirent("a"), new Dirent("b")]);
}
function readdir(dir: string, opts: { withFileTypes: true }): Promise<Dirent[]>;
function readdir(dir: string): Promise<string[]>;
function readdir(...args: any[]): Promise<any> {
  return host();
}
async function main(): Promise<void> {
  const es = await readdir("x", { withFileTypes: true });
  for (const entry of es) {
    console.log(entry.name);
  }
  const p: Promise<any> = Promise.resolve(3);
  const q: Promise<number> = p;
  console.log(await q);
  // (Unlike TypeScript, the value is checked: a promise of another type
  // rejects.)
  const bad: Promise<string> = p;
  try {
    await bad;
  } catch (e) {
    console.log("caught");
  }
}
main();
