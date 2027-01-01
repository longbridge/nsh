// An overload implementation's `unknown` result converted (checked) to the
// chosen signature's array of interfaces or object types.
interface Hop { id: number; outcome: "nominal" | "abort" }
function sig<T>(v: T, o?: number): T;
function sig<T = undefined>(): T | undefined;
function sig(...args: unknown[]): unknown { return args[0]; }
const b = sig<Hop[]>(Array.from({ length: 2 }, (_, i) => ({ id: i, outcome: "abort" })));
const xs = sig<{ x: number; y: number }[]>([{ x: 1, y: 2 }]);
const total = xs.reduce((acc, p) => acc + p.x * p.y, 0);
console.log(b.length, total);
