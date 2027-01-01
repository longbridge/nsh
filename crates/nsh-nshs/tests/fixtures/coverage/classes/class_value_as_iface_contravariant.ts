interface Ext { name: string }
interface ExtClass { configure(o?: Record<string, unknown> | null): Ext; extend(c: Ext): Ext; }
class Kit { private constructor() {} static configure(o?: unknown | null): Ext { return { name: "kit" }; } static extend(c: Ext): Ext { return c; } dispose(): void {} }
function make(xs: (ExtClass | Ext)[]) { return xs.map((x) => ("configure" in x ? x.configure().name : x.name)).join(); }
console.log(make([Kit, { name: "e" }]));
