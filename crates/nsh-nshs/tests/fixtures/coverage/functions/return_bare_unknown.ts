// `return;` where the return type is `unknown` (a callback typed
// `(key) => unknown`, or a declared `unknown`): `undefined`, as in TypeScript.
function capture(keys: string[], f: (key: string) => unknown): void {
  for (const k of keys) console.log(k, f(k));
}
capture(["a", "b"], (key) => {
  if (key === "a") return;
  return key.length;
});
function g(): unknown {
  return;
}
console.log(g());
