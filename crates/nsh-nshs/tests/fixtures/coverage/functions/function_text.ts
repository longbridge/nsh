// Functions as text: as of built-in ones, as a program has not its source.
const x: any = add;
function add(a: number, b: number) { return a + b; }
console.log(String(x), x + "", x.toString());
console.log(add.toString(), "" + add, `${add}`, String((n: number) => n));
class T { toString() { return "T!"; } } const u: unknown = new T(); console.log(String(u), String([add, 1]));
console.log(Error.stackTraceLimit); Error.stackTraceLimit = 3; console.log(Error.stackTraceLimit);
