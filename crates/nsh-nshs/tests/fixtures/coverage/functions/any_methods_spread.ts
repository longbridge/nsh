// Methods of `any` values, called with spread arguments or as `call`.
export {};
const x: any = [
  3,
  1,
  2
];
const a: any[] = [1];
const b: any[] = [];
console.log(x.slice(...a), x.slice(...b), x.slice(...[
  0,
  2,
  9
] as any[]), x.concat(...[[4], 5] as any[]));
const s: any = "hello";
console.log(s.slice(...a), s.indexOf(...["l", 3] as any[]), s.padEnd(...[7, "*"] as any[]), s.toUpperCase(...b));
x.push(...a);
x.splice(...[
  0,
  1,
  8,
  9
] as any[]);
console.log(x);
x.sort(...b);
console.log(x);
const n: any = 3.14159;
console.log(n.toFixed(...[2] as any[]));
const o: any = { slice: (...r: any[]) => r.length };
console.log(o.slice(...x));
try {
  (null as any).slice(...a);
} catch (e) {
  console.log(e instanceof TypeError);
}
{
  let n = 0;
  const next = () => ++n;
  const o: any = {
    call: (a: any, b: any) => [a, b],
    bind: (a: any, b: any) => [a, b]
  };
  console.log(o.call(next(), next()), n, o.bind(next(), next()), n);
  const f: any = (...r: any[]) => r;
  console.log(f.call(null, next()), f.bind(null, next())(next()), n, f.apply(null, [next()]));
  function g(this: any, k: number) {
    return this.v + k;
  }
  const h: any = g;
  console.log(h.call({ v: 1 }, 2), h.apply({ v: 1 }, [3]), h.bind({ v: 5 })(1), h.bind({ v: 5 }, 7)());
}
