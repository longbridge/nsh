// Functions as callbacks taking `...args: any[]` (setTimeout's, as TypeScript).
function later(f: (...args: any[]) => void, ...args: any[]): void { f(...args); }
later(() => console.log("no params"));
later((v: unknown) => console.log("v", v), 7);
later((a: number, b: string) => console.log(a, b), 1, "x");
new Promise((resolve) => later(resolve, 3)).then((v) => console.log("resolved", v));
// (Each timer started by the one before: an order that does not depend on
// how long the steps take.)
setTimeout(() => {
  console.log("plain");
  setTimeout((a: number, b: string) => {
    console.log("args", a, b);
    let n = 0;
    const id = setInterval((tag: string) => {
      n++;
      console.log(tag, n);
      if (n === 2) {
        clearInterval(id);
        new Promise((resolve) => setTimeout(resolve, 1)).then(() => console.log("resolved"));
      }
    }, 1, "tick");
  }, 1, 4, "x");
}, 1);
