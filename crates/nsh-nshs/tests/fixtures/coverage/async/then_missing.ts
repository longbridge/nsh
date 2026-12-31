// then, catch and finally where functions are missing.
const p = Promise.resolve(3); const bad: Promise<number> = Promise.reject(new Error("x"));
console.log(await bad.then(null, (e) => 4)); console.log(await bad.then(undefined, () => 5)); console.log(await p.then());
const f: ((n: number) => string) | null = Math.random() > 2 ? null : (n) => "n" + n; console.log(await p.then(f));
const g: ((n: number) => string) | undefined = Math.random() > 2 ? (n) => "n" + n : undefined; console.log(await p.then(g, null));
console.log(await bad.catch(undefined).catch(() => 9), await p.finally(undefined));
