// Built-in classes called without new.
function mk(): Error {
  return Error("plain");
}
try {
  throw Error("a");
} catch (e) {
  console.log((e as Error).message, (e as Error).name, e instanceof Error);
}
try {
  throw TypeError("b");
} catch (e) {
  console.log(
    (e as Error).message,
    (e as Error).name,
    e instanceof TypeError,
    e instanceof RangeError,
  );
}
try {
  throw RangeError("c");
} catch (e) {
  console.log((e as Error).message, (e as Error).name, e instanceof RangeError);
}
console.log(
  mk().message,
  String(SyntaxError("s")),
  String(ReferenceError("r")),
  String(EvalError("ev")),
  String(URIError("u")),
);
const c = Error("outer", { cause: mk() });
console.log((c.cause as Error).message, Error().message === "");
const d = Date();
console.log(typeof d, d.length > 20);
const arr = Array(3);
console.log(arr.length, Array(3).fill(0), Array<string>(2).fill("x"), Array(1, 2, 3));
const t: number[] = Array(4);
for (let i = 0; i < 4; i++) t[i] = i * i;
console.log(t);
console.log(
  Array.from(Array(3).keys()),
  [...Array(3).keys()],
  Array(3)
    .fill(null)
    .map((_, i) => i),
);
