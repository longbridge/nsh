// Classes declared inside functions and blocks.

function makeList(n: number): number {
  class Node {
    constructor(
      public value: number,
      public next: Node | null,
    ) {}
    static of(v: number): Node {
      return new Node(v, null);
    }
  }
  class List {
    head: Node | null = null;
    push(v: number): void {
      const n = Node.of(v);
      n.next = this.head;
      this.head = n;
    }
    sum(): number {
      let s = 0;
      let p = this.head;
      while (p !== null) {
        s += p.value;
        p = p.next;
      }
      return s;
    }
  }
  const l: List = new List();
  for (let i = 1; i <= n; i++) l.push(i);
  return l.sum();
}
print("" + makeList(10) + " " + makeList(4));

function other(): string {
  // Same name, different class.
  class Node {
    label = "other";
  }
  return new Node().label;
}
print(other());

{
  class Counter {
    static total = 0;
    add(): void {
      Counter.total++;
    }
  }
  const c = new Counter();
  c.add();
  c.add();
  print("" + Counter.total + " " + (c instanceof Counter));
}

// Class expressions bound to a constant.
const Point = class {
  constructor(
    public x: number,
    public y: number,
  ) {}
  plus(o: Point): Point {
    return new Point(this.x + o.x, this.y + o.y);
  }
};
const q = new Point(1, 2).plus(new Point(3, 4));
print("" + q.x + " " + q.y);
function local(): number {
  const Acc = class {
    total = 0;
    add(v: number): Acc {
      this.total += v;
      return this;
    }
  };
  return new Acc().add(5).add(6).total;
}
print("" + local());
