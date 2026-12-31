async function a() { console.log("a1"); await 1; console.log("a2"); await null; console.log("a3"); await "x"; console.log("a4"); }
async function b() { for (let i = 0; i < 6; i++) { await Promise.resolve(); console.log("b" + i); } }
const p: Promise<number> | null = Math.random() > 2 ? Promise.resolve(1) : null;
async function c() { await p; console.log("c1"); await p; console.log("c2"); }
a(); b(); c();
