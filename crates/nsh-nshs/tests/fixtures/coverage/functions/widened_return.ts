// A function returning a narrower type where one returning a wider type (or
// a union with `undefined`, for `void`) is expected.
function load(get: () => number | null, after: () => void): string {
  after();
  return `${get()}`;
}
console.log(load(() => 3, () => {}));

function onDone(cb: () => unknown): void {
  console.log("done", cb());
}
const logged = (): void => {
  console.log("ran");
};
onDone(logged);

const f: () => number = () => 7;
const g: () => number | string | undefined = f;
console.log(g());
