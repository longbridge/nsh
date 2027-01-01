export {};
class A { n = 1; add(): this { this.n++; return this; } maybe(b: boolean): this | null { return b ? this : null; } on<K extends string>(k: K, f: (k: K) => void): this { f(k); return this; } same(o: this): boolean { return o.n === this.n; } }
class B extends A { m = 2; mul(): number { return this.m * this.n; } override add(): this { super.add().mul(); return super.add(); } }
class C extends B { deep(): this { return this.add().add(); } }
console.log(new B().add().mul(), new C().deep().add().mul(), new B().maybe(true)?.mul(), new B().maybe(false)?.mul(), new B().on("x", (k) => console.log(k)).mul(), new B().same(new B()));
interface Shape { move(dx: number): this; pick<T>(v: T): this; next: this | null; } interface Circle extends Shape { r: number; grow(): this; }
class Impl implements Shape { x = 0; next: this | null = null; move(dx: number): this { this.x += dx; return this; } pick<T>(v: T): this { return this; } } class Round extends Impl implements Circle { r = 1; grow(): this { this.r *= 2; return this; } }
const c: Circle = new Round(); console.log(c.move(2).grow().move(3).r, c.pick(1).grow().r, c.next?.r); const s: Shape = c; console.log((s.move(1) as Impl).x);
class Box<T> { items: T[] = []; put(v: T): this { this.items.push(v); return this; } } class Named<T> extends Box<T> { name = ""; as(n: string): this { this.name = n; return this; } } console.log(new Named<number>().put(1).as("n").put(2));
abstract class Q { abstract clone(): this; twice(): [this, this] { return [this.clone(), this.clone()]; } } class R extends Q { v = 7; clone(): this { return this; } } console.log(new R().clone().v);
class Err extends Error { code = 1; withCode(c: number): this { this.code = c; return this; } } class Err2 extends Err { extra = "e"; } try { throw new Err2("m").withCode(4); } catch (e) { if (e instanceof Err2) console.log(e.code, e.extra, e.message); }
let q = new B(); q = q.add(); q = q.on("z", () => {}); console.log(q.n);
class G0 { get me(): this { return this; } self: this = this; list: G0[] = []; } class G1 extends G0 { z = 5; } console.log(new G1().me.z, new G1().self.z, new G1().me.self.me.z);
