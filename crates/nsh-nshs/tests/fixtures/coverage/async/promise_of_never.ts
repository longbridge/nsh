export function readFile(p0: string): Promise<Uint8Array>;
export function readFile(p0: string, p1: "utf8" | { encoding: "utf8" }): Promise<string>;
export function readFile(...args: any[]): Promise<any> { return Promise.resolve<any>(args.length > 1 ? "text" : new Uint8Array(2)); }
const fs: { readFile(path: string): Promise<Uint8Array>; readFile(path: string, encoding: "utf8" | { encoding: "utf8" }): Promise<string>; } = {
  readFile: readFile,
};
console.log((await fs.readFile("a")).length, await fs.readFile("a", "utf8"));
async function nope(): Promise<never> { throw new Error("nope"); }
const ps: Promise<unknown>[] = [nope(), Promise.resolve<unknown>(1)];
for (const p of ps) p.then((v) => console.log("v", v), (e) => console.log("e", e.message));
const q: Promise<number> = nope();
q.catch((e) => console.log("q", e.message));
