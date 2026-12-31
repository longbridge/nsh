// Callbacks with fewer parameters where a function with a rest parameter is
// expected (`setTimeout(() => ..., 10)`, `setTimeout(resolve, 10)`).
function later(handler: (...args: unknown[]) => void, ...args: unknown[]): void {
  handler(...args);
}
let n = 0;
later(() => { n += 1; });
later((...xs) => console.log(xs.length), 1, 2, 3);
function show(v: unknown): void { console.log("show", v); }
later(show, 7);
later(show);
async function run(): Promise<void> {
  await new Promise((resolve) => later(resolve));
  console.log("resolved", n);
}
run();
