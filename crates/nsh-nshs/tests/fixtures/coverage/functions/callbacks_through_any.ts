// Callbacks and generic methods called through `any`.
{
class Box { v = 3; map<U>(f: (v: number) => U): U { return f(this.v); } id<T>(x: T): T { return x; } }
const b: any = new Box();
console.log(b.id(4));
console.log(b.map((x: number) => x + 1));
const p: any = Promise.resolve(5);
p.then((v: any) => console.log(v));
}
{
class Box { v = 3; run(f: (v: number) => any): any { return f(this.v); } }
const b: any = new Box();
const g: any = (x: number) => x + 1;
const h = g as (x: number) => any;
console.log(h(3));
console.log(b.run((x: number) => x + 1));
console.log(b.run((x: any) => x + 1));
console.log(b.run((x: any) => { console.log("void"); }));
console.log(b.run(() => { console.log("void"); }));
}
{
const r: any = (f: (v: number) => any) => f(1);
try { console.log(r((x: number) => x + 1)); } catch (e) { console.log(String(e)); }
const o: any = { m(f: (v: number) => string): string { return f(1); } };
try { console.log(o.m((x: number) => "s" + x)); } catch (e) { console.log(String(e)); }
try { console.log(o.m((x: any) => "s" + x)); } catch (e) { console.log(String(e)); }
try { console.log(o.m((x: any): any => "s" + x)); } catch (e) { console.log(String(e)); }
try { console.log(o.m(() => "z")); } catch (e) { console.log(String(e)); }
}
{
const mk: any = { a(b: boolean): Promise<void> { return b ? Promise.resolve() : Promise.reject(new TypeError("no")); } };
const ok = () => console.log("ok"); const code = (e: any) => console.log(e.name);
(async () => {
  await mk.a(true).then(ok, code);
  await mk.a(false).then(ok, code);
  await (mk.a as any)().then(ok, code);
  await mk.a(false).catch(code);
  await mk.a(true).finally(() => console.log("fin"));
  mk.a(true).then(ok).then(() => console.log("two"));
})();
}
