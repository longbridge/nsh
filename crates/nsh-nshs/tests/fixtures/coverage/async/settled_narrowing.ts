// The results of Promise.allSettled narrowed at a constant index;
// Object.assign on an Error.
interface NodeErr extends Error {
  code?: string;
}
const mkErr = (c: string): NodeErr => Object.assign(new Error("m" + c), { code: c });
const settled = await Promise.allSettled([
  Promise.resolve(1),
  Promise.reject(mkErr("E1")),
  Promise.reject(new Error("e")),
]);
console.log(settled[1].status === "rejected" && settled[1].reason.code);
console.log(
  settled[1].status === "rejected" && settled[1].reason.message,
  settled[0].status === "fulfilled" && settled[0].value + 1,
);
const ps: Promise<number>[] = [Promise.resolve(1), Promise.reject(mkErr("E2"))];
const st = await Promise.allSettled(ps);
console.log(
  st[1].status === "rejected" && st[1].reason.code,
  st[1].status === "rejected" && st[1].reason instanceof Error,
);
for (const s of st) {
  if (s.status === "fulfilled") console.log(s.value);
  else console.log(String(s.reason), s.reason.message);
}
const vals = st.filter((s) => s.status === "fulfilled").map((s) => s.value);
console.log(vals);
const i = 1;
if (st[i].status === "rejected") console.log(st[i].reason.code);
