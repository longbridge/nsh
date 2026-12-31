class A { constructor(readonly n: number) {} get twice() { return this.n * 2; } }
abstract class B { }
const make = (C: any, ...args: number[]): any => new C(args[0]);
console.log(make(A, 4).twice, new (A as any)(5) instanceof A);
try { new (3 as any)(); } catch (e) { console.log(e.name); }
try { new ((() => 1) as any)(); } catch (e) { console.log(e.name); }
const D: any = Date; console.log(new D(0).getTime());
