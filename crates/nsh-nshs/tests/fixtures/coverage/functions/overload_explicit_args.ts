// Explicit type arguments of an overloaded generic function check the
// arguments against the chosen signature (an empty array included).
function f<T>(v: T): T { return v; }
const a = f<number[]>([]);
function g<T>(v: T, o?: number): T;
function g<T = undefined>(): T | undefined;
function g(...args: unknown[]): unknown { return args[0]; }
const b = g<number[]>([]);
console.log(a.length);
console.log(b?.length);
