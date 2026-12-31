export {};
class Model {
  static count = 0;
  static table = "models";
  name: string;
  constructor(name = "x") { this.name = name; Model.count++; }
  static create(name: string) { const m = new this(name); return m; }
  static describe(): string { return this.table + ":" + this.kind(); }
  static kind() { return "base"; }
  static async later() { await null; return this.kind(); }
  static *all() { yield this.table; yield this.kind(); }
  static is(x: unknown) { return x instanceof this; }
  static each(f: (n: string) => void) { [1, 2].forEach(() => f(this.table)); }
  static withDefault(a: string, b: string = this.table) { return a + b; }
}
class User extends Model {
  static table = "users";
  static kind() { return "user"; }
  static over() { return super.describe() + "!"; }
  static { this.table = this.table.toUpperCase(); }
}
console.log(Model.describe(), User.describe(), User.over());
const u = User.create("bob");
console.log(u.name, u instanceof User, Model.create("a") instanceof User, Model.count);
console.log(User.is(new Model()), User.is(u), Model.is(u));
console.log([...User.all()], [...Model.all()]);
User.each((n) => console.log(n));
console.log(User.withDefault("a"), Model.withDefault("a"));
User.later().then((x) => console.log(x));
class Reg {
  static #items: string[] = [];
  static add(s: string) { this.#items.push(s); return this; }
  static size() { return this.#items.length; }

}
Reg.add("a").add("b");
console.log(Reg.size());
const C = class { static n = 1; static inc() { return ++this.n; } };
console.log(C.inc(), C.inc());
class Single { private static inst: Single | null = null; static get instance() { if (!this.inst) this.inst = new this(); return this.inst; } static set v(x: number) { this.k = x; } static k = 0; }
console.log(Single.instance === Single.instance); Single.v = 4; console.log(Single.k);
class Base { static get label() { return "L" + this.id; } static id = 1; static make<T>(x: T): T[] { return [x, x].slice(this.id); } static wrap<T>(x: T) { return { x, id: this.id }; } }
class Der extends Base { static id = 0; static get label() { return "D" + super.label; } static baseId() { return super.id; } static wrap<T>(x: T) { return super.wrap(x); } }
console.log(Base.label, Der.label, Der.baseId(), Base.make("a"), Der.make("a"), Der.wrap(1), Base.wrap(2));
function mixed() { class Loc { static z = 3; static f() { return this.z; } } return Loc.f(); }
console.log(mixed());
class G1 { static of<T>(x: T): T { return x; } } class G2 extends G1 { static of(x: any): any { return "g2"; } } class G3 extends G1 { }
console.log(G1.of(1), G2.of(1), G3.of("q"));
