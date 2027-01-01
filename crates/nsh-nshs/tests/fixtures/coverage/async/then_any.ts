// `then` with a callback returning `any`, and `Promise.all` / `allSettled` of
// an `any[]`: promises of type arguments not known statically.
function text(): Promise<string> {
  return Promise.resolve('{"a": 1}');
}
function json(): Promise<any> {
  return text().then((t: string): any => JSON.parse(t));
}
json().then((v: any): void => console.log(v.a));
async function main2(): Promise<void> {
  const xs: any[] = [Promise.resolve(1), "a"];
  const r = await Promise.all(xs);
  console.log(r);
  const s = await Promise.allSettled(xs);
  console.log(s.length);
}
main2();
