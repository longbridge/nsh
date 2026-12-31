class Ext { constructor(readonly name: string) {} }
class A { static configure(o?: { a?: number }): Ext { return new Ext("a" + (o?.a ?? "")); } }
class B { static configure(o?: { b?: string }): Ext { return new Ext("b"); } }
class C { static configure(): Ext { return new Ext("c"); } }
console.log([A, B, C].map((e) => e.configure().name).join());
