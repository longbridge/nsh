export {};
{
const o = {} as { a?: { b?: number }; c?: number }; const { a: { b = 3 } = {}, c = 1 } = o; console.log(b, c);
function f({ x = 1, y: { z = 2 } = {} }: { x?: number; y?: { z?: number } } = {}) { return x + z; } console.log(f(), f({ y: { z: 5 } }));
const { d: { e } = { e: 4 } } = {} as { d?: { e: number } }; console.log(e);
}
{
const tup = [1, "a", true] as const; const [t1, ...tr] = tup; console.log(t1, tr, tr.length, tr[0]); const t: [number, string, boolean] = [1, "b", false]; const [a, ...b] = t; console.log(b); function f(...[x, ...y]: [number, string, boolean]) { return y; } console.log(f(1, "z", true));
const [, second, ...none] = [1, 2] as [number, number]; console.log(second, none);
}
