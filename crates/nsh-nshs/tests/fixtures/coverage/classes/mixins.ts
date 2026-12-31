// Mixins: functions giving a class that extends the one they are given.
type Ctor<T = {}> = new (...args: any[]) => T;
class Point { static made = 0; constructor(public x: number, public y = 2, readonly o?: string) { Point.made++; } sum() { return this.x + this.y; } }
const Tagged = <B extends Ctor<Point>>(Base: B, tag: string) => class Tagged extends Base { tag = tag; static kind = "tagged:" + tag; label() { return this.tag + this.sum(); } };
function Timed<B extends Ctor>(Base: B) { class Timed extends Base { at = 5; constructor(...args: any[]) { super(...args); this.at += args.length; } age() { return this.at; } } return Timed; }
class Named extends Timed(Tagged(Point, "t")) { name = "N"; hello() { return this.name + this.label() + this.age(); } }
const n = new Named(1, 5); console.log(n.hello(), n.x, n instanceof Point, Named.kind, Point.made);
const T2 = Timed(Error); const e = new T2("boom"); console.log(e.message, e.age(), e instanceof Error);
class Plain {} class Two extends Timed(Timed(Plain)) {} console.log(new Two().age());
function local() { const K = Tagged(Point, "k"); return new K(3).label(); } console.log(local());
const D = Tagged(class extends Point { sum() { return 100; } }, "d"); console.log(new D(1).label());
