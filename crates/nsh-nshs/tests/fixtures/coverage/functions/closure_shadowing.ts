// A nested function's own variable of an outer variable's name hides it:
// the outer one keeps its narrowing; captures stay correct.
function scan(s: string): number {
  const helper = () => {
    const m = /q/.exec(s);
    return m ? 1 : 0;
  };
  let m: RegExpExecArray | null;
  if ((m = /a(b)/.exec(s))) return m.index + helper();
  return -1;
}
console.log(scan("ab"), scan("x"));
function counts(): number[] {
  let count = 0;
  const inner = () => {
    let count = 5;
    count++;
    return count;
  };
  const bump = () => {
    count++;
  };
  bump();
  bump();
  return [count, inner()];
}
console.log(counts().join(","));
let shared = 0;
const read = () => {
  {
    const shared = 9;
    if (shared < 0) return shared;
  }
  return shared;
};
shared = 3;
console.log(read());
