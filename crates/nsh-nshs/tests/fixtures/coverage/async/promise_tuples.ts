function later<T>(v: T): Promise<T> {
  const p = new Promise<T>();
  Promise.resolve(0).then((x: number): number => { p.fulfill(v); return x; });
  return p;
}
function failing(m: string): Promise<boolean> {
  return Promise.reject<boolean>(new Error(m));
}
async function main(): Promise<void> {
  const [n, s] = await Promise.all([later(1), later("two")]);
  console.log(n + 1, s.length);
  const t = await Promise.all([later(true), 5, "x"]);
  console.log(t[0], t[1] * 2, t[2]);
  const same = await Promise.all([later(1), 2]);
  console.log(same.length, same[0] + same[1]);
  try { await Promise.all([later(1), failing("nope")]); } catch (e) { console.log("all:", e.message); }
  const rs = await Promise.allSettled([later(1), failing("bad")]);
  const r0 = rs[0];
  const r1 = rs[1];
  console.log(
    r0.status,
    r0.status === "fulfilled" ? r0.value : r0.reason.message,
    r1.status,
    r1.status === "rejected" ? r1.reason.message : r1.value,
  );
  const first = await Promise.race([later("s"), Promise.resolve(3)]);
  console.log(typeof first, first);
  const ok = await Promise.any([failing("a"), later(7)]);
  console.log(ok);
}
main();
