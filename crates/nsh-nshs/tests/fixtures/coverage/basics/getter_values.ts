// Values of getters read through `any` and through types of more values:
// what they are is known from the getter (`flow` in `mir`).
function kind(v: unknown): string {
  if (typeof v === "number") return "number " + v;
  if (typeof v === "boolean") return "boolean " + v;
  if (typeof v === "string") return "string " + v;
  return v === undefined ? "undefined" : "object";
}
const o: any = {
  get n() {
    return 1;
  },
  get b() {
    return true;
  },
  get s() {
    return "x";
  },
  plain: 2,
};
class C {
  get n() {
    return 3;
  }
  get b(): boolean {
    return false;
  }
}
function each(o: any): string {
  return [kind(o.n), kind(o.b), kind(o.s), kind(o.plain)].join(", ");
}
console.log(each(o));
console.log(each(new C()));
function some(v: { n: number | string; b: unknown }): string {
  return kind(v.n) + ", " + kind(v.b);
}
console.log(some(o), "|", some(new C()));
console.log(String(o.n) + String(o.b), `${o.n} ${o.b}`);
