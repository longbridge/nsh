// Functions that return `never`, or are only said to.
function fail(n: number): never { throw new RangeError("big " + n); }
try { const x: any = fail(9); console.log("after", typeof x); } catch (e) { console.log("1", e.message); }
try { const x = fail(9); console.log("after", typeof x); } catch (e) { console.log("2", e.message); }
const g: (n: number) => never = fail;
try { const x: any = g(9); console.log("after", typeof x); } catch (e) { console.log("3", e.message); }
const h = fail as (n: number) => never;
try { h(9); console.log("after"); } catch (e) { console.log("4", e.message); }
function show(n: number): string { if (n > 5) throw new RangeError("big " + n); return "s" + n; }
const k = show as never as (n: number) => never;
try { k(9); console.log("after k"); } catch (e) { console.log("5", e.message); }
const k2 = show as never as (n: number) => string;
try { console.log(k2(4)); k2(9); console.log("after k2"); } catch (e) { console.log("6", e.message); }
const k3 = show as any as (n: number) => never;
try { k3(9); console.log("after k3"); } catch (e) { console.log("7", e.message); }
try { k3(3); console.log("after k3"); } catch (e) { console.log("8", e.message); }
function att(f: () => unknown): string { try { f(); return "rendered"; } catch (e) { return e.message; } }
console.log(att(() => fail(7)));
function num(f: () => number): number { try { return f() + 1; } catch (e) { return -1; } }
console.log(num(() => fail(7)), num(() => { throw new Error("x"); }));
let y: any = 1;
try { y = fail(6); } catch (e) { console.log(y, e.message); }
