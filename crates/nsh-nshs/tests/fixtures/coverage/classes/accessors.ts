class Temperature {
  private celsius = 0;
  get fahrenheit(): number {
    return this.celsius * 1.8 + 32;
  }
  set fahrenheit(f: number) {
    this.celsius = (f - 32) / 1.8;
  }
  get c(): number {
    return this.celsius;
  }
}

const t = new Temperature();
t.fahrenheit = 212;
print("" + t.c + " " + t.fahrenheit);
t.fahrenheit += 18;
print("" + t.c);

class Counter {
  private n = 0;
  log: string[] = [];
  get value(): number {
    this.log.push("get");
    return this.n;
  }
  set value(v: number) {
    this.log.push("set " + v);
    this.n = v;
  }
}

const c = new Counter();
const a = c.value++;
const b = ++c.value;
print("" + a + " " + b + " " + c.value);
let joined = "";
for (const l of c.log) joined += l + ",";
print(joined);

// Accessors are virtual.
class Shape {
  get name(): string {
    return "shape";
  }
  describe(): string {
    return "a " + this.name;
  }
}
class Circle extends Shape {
  get name(): string {
    return "circle";
  }
}
const shapes: Shape[] = [new Shape(), new Circle()];
for (const s of shapes) print(s.describe() + " " + s.name);

// Receivers with side effects are evaluated once.
let calls = 0;
function pick(): Counter {
  calls++;
  return c;
}
pick().value += 10;
print("" + calls + " " + c.value);

// Static accessors and static blocks.
class Config {
  static items: string[] = [];
  private static level_ = 1;
  static get level(): number {
    return Config.level_;
  }
  static set level(v: number) {
    Config.level_ = v;
  }
  static {
    Config.items.push("init");
    Config.level = 3;
  }
  static last = Config.level * 2;
}
print("" + Config.level + " " + Config.last + " " + Config.items.length);
Config.level *= 5;
print("" + Config.level);

// `accessor` fields.
class Box {
  accessor width = 4;
  static accessor count: number = 0;
}
const bx = new Box();
bx.width += 1;
Box.count++;
print("" + bx.width + " " + Box.count);

// Methods as values.
class Greeter {
  constructor(private greeting: string) {}
  greet(name: string): string {
    return this.greeting + ", " + name;
  }
  static shout(s: string): string {
    return s + "!";
  }
}
class LoudGreeter extends Greeter {
  greet(name: string): string {
    return super.greet(name) + "!!";
  }
}
const g: Greeter = new LoudGreeter("hi");
const f = g.greet;
print(f("bob"));
function each(xs: string[], fn: (s: string) => string): string {
  let out = "";
  for (const x of xs) out += fn(x) + "|";
  return out;
}
print(each(["x", "y"], new Greeter("yo").greet));
const s = Greeter.shout;
print(s("hey"));

// Interfaces with accessor signatures.
interface Named {
  get id(): string;
}
interface Settable {
  get v(): number;
  set v(x: number);
}
class Item {
  id = "item-1";
  v = 1;
}
const n: Named = new Item();
const st: Settable = new Item();
st.v = 7;
print(n.id + " " + st.v);
