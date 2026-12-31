export {}; const sym = Symbol("s"); const NAME = "run"; const os = { [sym]: 1, a: 2 }; console.log(os[sym], os.a);
class K { [sym] = 3; static [sym] = 4; [NAME](n: number) { return n + this[sym]; } get [Symbol.for("q")]() { return "q"; } }
console.log(new K()[sym], K[sym], new K().run(1), new K()[NAME](2), new K()[Symbol.for("q")]); interface HasS { [sym]: number } const hs: HasS = os; console.log(hs[sym]);
const insp = Symbol.for("nodejs.util.inspect.custom"); class P { [insp]() { return "P!"; } } console.log(new P()[insp]());
namespace N { export const k = Symbol("k"); export class Q { [k] = "in"; } } console.log(new N.Q()[N.k]);
