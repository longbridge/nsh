function f1(a: number | null, b: string | null) {
  let start = a;
  if (start != null && b) { start += 1; }
  console.log(start);
}
function f2(a: number | null) {
  let start = a;
  if (start != null) { start += 1; }
  console.log(start);
}
function f3(a: number | null) {
  let start = a;
  if (start != null) { start = start + 1; }
  console.log(start);
}
f1(1, "x"); f2(1); f3(1);
