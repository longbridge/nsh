// Mixed spread args, required param after defaulted param,
// destructuring rest params, rest/optional interface methods, nested overloads.

// 1. Mixed spread arguments with positional args and multiple spreads
function sum(prefix: string, ...nums: number[]): string {
  let total = 0;
  for (const n of nums) total += n;
  return prefix + ":" + total;
}
const a = [1, 2];
const b = [10, 20];
print(sum("mix", 0, ...a, 5, ...b, 100));

// 2. Required parameter after a defaulted parameter
function fmt(prefix = "def", value: number, suffix = "!"): string {
  return prefix + "=" + value + suffix;
}
print(fmt(undefined, 7));
print(fmt("ok", 8));
print(fmt(undefined, 9, "?"));

// 3. Destructuring rest parameters (array & tuple)
function headAndTail(...[head, ...tail]: number[]): string {
  return head + "|" + tail.join(",");
}
print(headAndTail(10, 20, 30, 40));

function pairSum(...[label, n]: [string, number]): string {
  return label + "=" + (n * 2);
}
print(pairSum("dbl", 21));
const tup: [string, number] = ["tup", 5];
print(pairSum(...tup));

// 4. Rest & optional parameters in interface methods
interface Formatter {
  join(sep: string, ...parts: string[]): string;
  tag(name: string, extra?: string): string;
}
class SimpleFmt implements Formatter {
  join(sep: string, ...parts: string[]): string {
    return parts.join(sep);
  }
  tag(name: string, extra?: string): string {
    return extra === undefined ? name : name + ":" + extra;
  }
}
const f: Formatter = new SimpleFmt();
const mid = ["b", "c"];
print(f.join("-", "a", ...mid, "d"));
print(f.tag("x") + "|" + f.tag("x", "y"));

// 5. Nested function overloads
function outer(): string {
  function parse(x: number): string;
  function parse(x: string): number;
  function parse(x: number | string): string | number {
    if (typeof x === "number") return "N" + x;
    return x.length;
  }
  const s: string = parse(42);
  const n: number = parse("hello");
  return s + ":" + n;
}
print(outer());
