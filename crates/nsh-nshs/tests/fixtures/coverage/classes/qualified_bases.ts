export {};
namespace N { export class Base { constructor(public n = 1) {} hi() { return "hi" + this.n; } } export interface I { hi(): string } export namespace Deep { export abstract class B2<T> { abstract v(): T; both() { return [this.v(), this.v()]; } } } }
class D extends N.Base implements N.I { constructor() { super(5); } hi() { return super.hi() + "!"; } }
class E2 extends N.Deep.B2<string> { v() { return "v"; } }
console.log(new D().hi(), new D() instanceof N.Base, new E2().both());
interface P { a: number; b?: string }
class Q implements Partial<P> { a = 1; }
type Al = { z: number }; class Z implements Al { z = 3; }
class W implements Pick<P, "a"> { a = 4; }
console.log(new Q().a, new Z().z, new W().a);
const K = { Inner: class { q = 1; } }; 
console.log(new K.Inner().q);
