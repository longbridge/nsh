// Properties of generic and overloaded functions, and of function expressions with a type.
export {};
function f<T>(x: T) {
  return x;
}
f.count = 1;
f.count++;
console.log(f.count, f(2) + 1, f("s").length);
const g = f;
console.log(g("q"), g.count);
console.log([1, 2].map(f)[0] + 1);
function o(x: number): number;
function o(x: string): string;
function o(x: any): any {
  return x;
}
o.tag = "t";
console.log(o(1) + 1, o("a").length, o.tag);
const og = o;
console.log(og(2), og.tag);
interface Fn {
  (x: number): string;
  tag: string;
}
const h = ((x: number) => "" + x) as Fn;
h.tag = "t";
console.log(h(1), h.tag);
function mk(): Fn {
  const k = ((x) => "g" + x) as Fn;
  k.tag = "z";
  return k;
}
console.log(mk()(2), mk().tag);
namespace N {
  export function f<T>(x: T) {
    return [x];
  }
  f.k = "k";
}
console.log(N.f(1), N.f.k);
