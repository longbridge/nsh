class E2 extends Error { code = "X1"; }
async function f(): Promise<number> { throw new E2("x"); }
f().catch((e) => console.log(e.code, e.message, e instanceof E2));
f().then((v) => String(v), (e) => `${e.constructor.name}:${e.code}`).then((s) => console.log(s));
function rep(e: Error): void { console.log("rep", e.message); }
f().catch(rep);
f().catch((e: Error) => 5).then((n) => console.log(n + 1));
f().catch((e: unknown) => String(e)).then((n) => console.log(n));
const m = await f().then(() => "ok", (e) => e.message);
console.log(m.length);
const r: string = await f().then(() => "listed", (e) => `${e.name}`);
console.log(r);
f().catch(() => 0).then(console.log);
