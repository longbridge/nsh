function f(e: Error): string {
  if (e instanceof Error) return e.message;
  const y = e;
  return String(y);
}
console.log(f(new TypeError("x")));
function tag(x: number): string { return "n=" + x; }
let s = "";
for (let i = 0; i < 3; i++) s += tag(i) + f(new Error("e"));
console.log(s);
