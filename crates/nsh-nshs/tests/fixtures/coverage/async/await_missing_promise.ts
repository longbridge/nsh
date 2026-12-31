const o: any = { set(): any { return undefined; } };
interface A { set(): Promise<void>; }
const a = o as A;
async function f(): Promise<void> { await a.set(); console.log("after"); }
f().then(() => console.log("done"), (e) => console.log(String(e)));
