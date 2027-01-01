// Overloads told by literal values, with optional parameters, implemented
// with any.
interface Q {
  f(x: string): string;
  f(x: string[]): string[];
}
class QC implements Q {
  f(x: string): string;
  f(x: string[]): string[];
  f(x: any) {
    return x;
  }
}
const q: Q = new QC();
console.log(q.f("a"), q.f(["b"]));
interface El {
  create(t: "div"): { d: number };
  create(t: "span"): { s: number };
  create(t: string, o?: { is?: string }): { t: string };
}
class Doc implements El {
  create(t: "div"): { d: number };
  create(t: "span"): { s: number };
  create(t: string, o?: { is?: string }): { t: string };
  create(t: string, o?: { is?: string }) {
    return { d: 1, s: 2, t: t + (o?.is ?? "") };
  }
}
const d: El = new Doc();
console.log(
  d.create("div").d,
  d.create("span").s,
  d.create("x", { is: "y" }).t,
  d.create("z").t,
);
