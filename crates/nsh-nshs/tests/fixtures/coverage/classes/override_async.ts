// Overriding `async` methods whose promises are of other types.

class An1 { n = "an"; } class Dog1 extends An1 { d = 1; }
class A1 { async m(x: number) { return new An1(); } async v() { } async o() { return { a: 1 }; } l() { return [new An1()]; } f() { return (x: number) => { }; } }
class B1 extends A1 { async m(x: number) { return new Dog1(); } async v() { console.log("v"); } async o() { return { a: 1, b: 2 }; } l() { return [new Dog1()]; } f() { return (x: number) => 3; } }
async function main1() { for (const a of [new A1(), new B1()] as A1[]) { console.log((await a.m(2)).n, (await a.o()).a, a.l()[0].n); await a.v(); a.f()(1); } }

class A2 { async m(x: number) { return x > 0 ? x : null; } }
class B2 extends A2 { async m(x: number) { return x + 1; } }
async function main2() { for (const a of [new A2(), new B2()] as A2[]) { console.log(await a.m(2)); } }

class A3 { async v() { } async w(): Promise<void> { } }
class B3 extends A3 { async v() { return 5; } async w() { return "s"; } }
async function main3() { for (const a of [new A3(), new B3()] as A3[]) { await a.v(); await a.w(); console.log("done"); } }

class A4 { async m(x: number) { return x > 0 ? x : null; } *g(): Generator<number | string> { yield 1; } }
class B4 extends A4 { async m(x: number) { return x + 1; } *g(): Generator<number | string> { yield "x"; } }
async function main4() { for (const a of [new A4(), new B4()] as A4[]) { console.log(await a.m(2), [...a.g()]); } }

async function all() { await main1(); await main2(); await main3(); await main4(); }
all();
