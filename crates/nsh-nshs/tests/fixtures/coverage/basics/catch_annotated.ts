// catch variables declared any and unknown.
try {
  throw new Error("a");
} catch (e: any) {
  console.log(e.message, e.code, e instanceof Error, typeof e);
}
try {
  throw new TypeError("b");
} catch (e: unknown) {
  console.log(e instanceof TypeError, e instanceof Error ? e.message : "?", String(e));
}
class My extends Error {
  code = 7;
}
try {
  throw new My("c");
} catch (e: any) {
  console.log(e.code, e.message);
}
try {
  throw new My("c");
} catch (e: unknown) {
  if (e instanceof My) console.log(e.code);
  else console.log("?");
}
function f() {
  try {
    throw new Error("x");
  } catch (e: any) {
    return e?.message ?? "none";
  } finally {
    console.log("fin");
  }
}
console.log(f());
try {
  throw new Error("r");
} catch (e: any) {
  try {
    throw e;
  } catch (g: unknown) {
    console.log(g === e);
  }
}
const g = (e: unknown) => (e as Error).message;
try {
  throw new Error("h");
} catch (err: unknown) {
  console.log(g(err));
}
try {
  throw new Error("h");
} catch (err: any) {
  const m: string = err.message;
  console.log(m.length, err.stack !== undefined);
}
