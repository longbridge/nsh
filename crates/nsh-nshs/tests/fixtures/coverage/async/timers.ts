const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));
setTimeout(() => console.log("t30"), 30);
setTimeout(() => console.log("t0"), 0);
setTimeout(() => console.log("t10"), 10);
const id = setTimeout(() => console.log("never"), 5);
clearTimeout(id);
Promise.resolve().then(() => console.log("micro"));

function ticks(): Promise<number> {
  return new Promise<number>((resolve) => {
    let n = 0;
    const iv = setInterval(() => {
      n++;
      console.log("tick", n);
      if (n === 3) {
        clearInterval(iv);
        resolve(n);
      }
    }, 2);
  });
}

const handler = { count: 1, bump: () => { handler.count++; } };
handler.bump();
console.log("count", handler.count);

async function main() {
  await sleep(60);
  console.log("woke");
  setTimeout(() => {
    console.log("nested");
    Promise.resolve().then(() => console.log("micro2"));
  }, 1);
  setTimeout(() => console.log("after"), 1);
  await sleep(20);
  console.log("ticks", await ticks());
  const start = Date.now();
  await sleep(25);
  console.log("slept", Date.now() - start >= 20);
}
main();
console.log("sync");
