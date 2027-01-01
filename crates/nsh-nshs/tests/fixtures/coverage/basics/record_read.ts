// Dictionary reads are `T` (as in TypeScript); a missing entry is
// `undefined`, as in JavaScript.
type Person = { name: string };
const people: Record<string, Person> = { mira: { name: "Mira" } };
const n: Record<string, number> = { a: 1 };
const p: Person = people.mira;
console.log(p.name, people["mira"].name, n.a + 1);
console.log(people.bob ?? "none", people.bob?.name, n.b ?? -1, n["b"] === undefined);
if (people.bob) console.log("bob?");
else console.log("no bob");
const k = "zed";
console.log(k in people, people[k]?.name);
const opt: Record<string, number> | undefined = n;
console.log(opt?.a, opt?.zz);
try {
  console.log(people.bob.name);
} catch (e) {
  console.log("missing:", e instanceof TypeError);
}
const u: Record<string, string | undefined> = {};
const s: string | undefined = u.x;
console.log(s);
const { mira } = people;
console.log(mira.name);

// Compound assignments to entries.
const key = "a";
n.c = 3;
n.c += 4;
n["d"] = 1;
n["d"]++;
n[key] *= 10;
++n.a;
const t: Record<string, string> = { x: "a" };
t.x += "b";
console.log(n.c, n.d, n.a, t.x);
n.zz += 1;
console.log(n.zz);

// Assignments narrow fields; an assignment's value has the assigned type.
class Cache {
  private version = 0;
  private analyzed: Promise<number> | undefined;
  model(): Promise<number> {
    if (!this.analyzed) {
      const version = this.version;
      this.analyzed = Promise.resolve(version + 5).catch((e) => {
        if (version < 0) return this.model();
        throw e;
      });
    }
    return this.analyzed;
  }
}
const byName = new Map<string, { scoped: string[] }>();
function add(name: string) {
  let named = byName.get(name);
  if (!named) byName.set(name, (named = { scoped: [] }));
  named.scoped.push(name);
}
add("a");
add("a");
console.log(byName.get("a")!.scoped.length);
const rows: number[][] = [[]];
(rows[0] ??= []).push(1);
console.log(rows[0].length);
new Cache().model().then((v) => console.log("model", v));
Promise.reject<number>(new Error("x"))
  .catch(() => Promise.resolve(7))
  .then((v) => console.log("caught", v));
