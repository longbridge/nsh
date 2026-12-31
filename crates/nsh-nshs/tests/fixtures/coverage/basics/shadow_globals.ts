// A module's own declarations shadow the standard library's globals (as in
// a TypeScript module file); the library itself keeps using its own.
export {};

class Map {
  get(k: string): string {
    return "mine:" + k;
  }
}
function isNaN(x: number): string {
  return "my isNaN " + x;
}
const Math = { sqrt: (x: number): number => x * 10 };
class Error {
  msg = "my error";
}
interface Iterator {
  foo: number;
}
function parseInt(s: string): number {
  return s.length;
}

print(new Map().get("a"));
print(isNaN(3));
print(`${Math.sqrt(4)}`);
print(new Error().msg);
const it: Iterator = { foo: 1 };
print(`${it.foo}`);
print(`${parseInt("hello")}`);

// The standard library still sees its own `Map`, `Math`, `Error`, ...
const s = new Set<number>([1, 2, 2]);
print(`${s.size}`);
print(Array.from({ length: 3 }, (_, i) => i * 2).join(","));
try {
  JSON.parse<{ a: number }>("{");
} catch (err) {
  print(`${err instanceof SyntaxError}`);
}
async function f(): Promise<number> {
  return 1;
}
f().then((v) => print(`${v}`));
print(`${Number.isNaN(NaN)} ${Number.parseInt("12")}`);
