// Default parameter values, rest parameters and spread arguments.

function greet(name: string, greeting: string = "hello", times: number = 1): string {
  let s = "";
  for (let i: number = 0; i < times; i++) {
    s += greeting + " " + name + ";";
  }
  return s;
}
print(greet("a"));
print(greet("b", "hi"));
print(greet("c", "yo", 2));

// Defaults may use earlier parameters; types may be inferred from them.
function area(w: number, h = w, scale = 1): number {
  return w * h * scale;
}
print("" + area(3) + " " + area(3, 4) + " " + area(3, 4, 2));

// Optional and default parameters mixed.
function label(x: number, unit?: string, sep: string = ":"): string {
  return "" + x + sep + (unit ?? "none");
}
print(label(1) + " " + label(2, "kg") + " " + label(3, "m", "="));

// Rest parameters.
function sum(...xs: number[]): number {
  let t: number = 0;
  for (const x of xs) {
    t += x;
  }
  return t;
}
const nums: number[] = [4, 5, 6];
print("" + sum() + " " + sum(1) + " " + sum(1, 2, 3) + " " + sum(...nums));
function joinWith(sep: string, ...parts: string[]): string {
  let s = "";
  for (let i: number = 0; i < parts.length; i++) {
    if (i > 0) {
      s += sep;
    }
    s += parts[i];
  }
  return s;
}
print(joinWith("-", "a", "b", "c") + " " + joinWith("+"));
function firstOr<T>(fallback: T, ...items: T[]): T {
  return items.length > 0 ? items[0] : fallback;
}
print(firstOr("z") + " " + firstOr("z", "y") + " " + firstOr(0, ...nums));

// Methods, constructors, overrides, super, static.
class Counter {
  count: number;
  constructor(start: number = 10, public step: number = 1) {
    this.count = start;
  }
  add(n: number = this.step): number {
    this.count += n;
    return this.count;
  }
  static make(start: number = 100): Counter {
    return new Counter(start);
  }
}
class Doubler extends Counter {
  add(n: number = 2): number {
    return super.add(n * 2);
  }
  addTwice(): number {
    super.add();
    return super.add();
  }
}
const c = new Counter();
print("" + c.add() + " " + c.add(5) + " " + new Counter(1, 3).add());
const cs: Counter[] = [new Counter(0), new Doubler(0)];
for (const k of cs) {
  print("" + k.add() + " " + k.add(1));
}
print("" + new Doubler(0).addTwice() + " " + Counter.make().count + " " + Counter.make(7).count);

// `this` parameters are type annotations only.
function plain(this: void, x: number): number {
  return x + 1;
}
print("" + plain(1));
