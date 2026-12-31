// Classes: fields, methods, constructors, inheritance, virtual dispatch,
// super calls, static members, instanceof, access through objects.
abstract class Shape {
  static count: number = 0;
  readonly name: string;

  constructor(name: string) {
    this.name = name;
    Shape.count++;
  }

  abstract area(): number;

  describe(): string {
    return `${this.name} with area ${this.area()}`;
  }
}

class Rect extends Shape {
  constructor(public w: number, public h: number) {
    super("rect");
  }

  area(): number {
    return this.w * this.h;
  }
}

class Square extends Rect {
  constructor(side: number) {
    super(side, side);
  }

  describe(): string {
    return "square: " + super.describe();
  }
}

class Circle extends Shape {
  r: number;
  constructor(r: number) {
    super("circle");
    this.r = r;
  }
  area(): number {
    return 3 * this.r * this.r;
  }
}

const shapes: Shape[] = [new Rect(2, 3), new Square(4), new Circle(1)];
let total = 0;
for (const s of shapes) {
  print(s.describe());
  total += s.area();
}
print(`total area ${total}, ${Shape.count} shapes`);
print(`instanceof: ${shapes[1] instanceof Rect} ${shapes[1] instanceof Square} ${shapes[0] instanceof Square} ${shapes[2] instanceof Rect}`);

// Field initializers, private members, counters, objects in fields.
class Counter {
  private n: number = 0;
  step: number;
  log: string[] = [];

  constructor(step: number) {
    this.step = step;
  }

  tick(): number {
    this.n += this.step;
    this.log.push("n=" + this.n);
    return this.n;
  }

  static make(): Counter {
    return new Counter(5);
  }
}

const c = Counter.make();
c.tick();
c.tick();
c.step = 1;
c.tick();
print(`counter ${c.tick()} log ${c.log.length}: ${c.log[0]} ${c.log[3]}`);

// A linked list of objects survives collections.
class Node {
  constructor(public value: number, public next: Node[]) {}
}
let head = new Node(0, []);
for (let i: number = 1; i <= 1000; i++) {
  head = new Node(i, [head]);
  const garbage = new Node(-1, []);
}
let sum: number = 0;
let cur = head;
while (cur.next.length > 0) {
  sum += cur.value;
  cur = cur.next[0];
}
print("list sum " + sum);

// Object identity.
const a = new Circle(2);
const b = a;
print(`identity ${a == b} ${a == new Circle(2)}`);

// Mixed-size fields keep their values.
class Mixed {
  flag = true;
  byte: number = 200;
  small: number = -7;
  big: number = 1 << 40;
  ratio: number = 0.5;
  label = "mixed";
}
const m = new Mixed();
m.byte += 100;
print(`${m.flag} ${m.byte} ${m.small} ${m.big} ${m.ratio} ${m.label}`);
