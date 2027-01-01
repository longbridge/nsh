// A lambda whose `void` return type is its context's may return values
// (discarded); an `async` arrow calling itself by its constant's name.
function on(h: (key: string) => void) {
  h("a");
  h("b");
}
on((key) => {
  console.log(key);
  if (key === "a") return;
  return false;
});
const settled = () => {
  let n = 0;
  const step = async () => {
    n++;
    if (n < 3) {
      setTimeout(step, 1);
      return;
    }
    console.log("done", n);
  };
  step();
};
settled();
