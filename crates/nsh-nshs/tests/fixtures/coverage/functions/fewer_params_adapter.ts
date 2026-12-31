const dayNames = (names: string[]) => (i: number) => names[i] ?? "?";
function axis(format?: ((v: number, i: number) => string | null) | undefined) { return format ? [0, 1, 2].map((v, i) => format(v, i)).join() : "-"; }
console.log(axis(dayNames(["a", "b", "c"])), axis());
const cb: (a: string, b: number, c: boolean) => void = (a: string) => console.log("cb", a);
cb("x", 1, true);
const g = (x: number) => x * 2;
console.log([1, 2, 3].map(g).join());
