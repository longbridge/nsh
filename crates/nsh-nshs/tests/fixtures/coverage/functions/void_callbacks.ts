// Functions with results where a `void` callback is expected: the result
// is not used (async functions included), as in TypeScript.
function run(cb: () => void): void { cb(); }
function each(xs: number[], f: (x: number) => void): void { for (const x of xs) f(x); }
const out: number[] = [];
run(() => out.push(1));
each([1, 2], (x) => out.push(x));
run(async () => { out.push(9); });
const named = (): number => 3;
run(named);
const h: { on?: () => void } = { on: async () => { console.log("on"); } };
h.on?.();
console.log(out.join(","));
