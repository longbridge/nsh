type Perm = "default" | "denied" | "granted";
const perm = (): Promise<Perm> => Promise.resolve<Perm>("granted");
const asked = (value: Promise<string>) => void value.then((p) => console.log("got", p));
asked(perm());
const xs: readonly string[] = ["denied", "granted"] as Perm[];
console.log(xs.length);
class Box<T> { constructor(public v: T) {} }
const b: Box<string> = new Box<Perm>("denied");
console.log(b.v);
