// Classes with an index signature.
export {};
class Bag {
  [k: string]: number | string;
  size = 0;
  add(k: string, v: number): this {
    this[k] = v;
    this.size = Object.keys(this).length - 1;
    return this;
  }
}
class B2 extends Bag {
  extra = "e";
}
{
  class Bag {
    [k: string]: any;
    size = 0;
    add(k: string, v: number): this {
      this[k] = v;
      this.size++;
      return this;
    }
    get total(): number {
      return this.size * 2;
    }
  }
  class B2 extends Bag {
    extra = "e";
  }
  const b = new Bag().add("a", 1).add("b", 2);
  console.log(b, b.a, b["b"], b.zz, b.total, "a" in b, "q" in b);
  const c = new B2();
  c.foo = [1];
  c["bar"] = { x: 1 };
  c.n = 1;
  c.n += 2;
  c.n++;
  console.log(c, c.n, c.extra);
  delete c.foo;
  console.log(Object.entries(c), JSON.stringify(c), { ...c });
  for (const k in c) console.log(k, c[k]);
  class G<T> {
    [k: string]: T | undefined;
    first?: T;
  }
  const g = new G<number>();
  g.p = 4;
  g["q"] = 5;
  console.log(g.p, g["r"], Object.keys(g), g);
  const { size, ...others } = b;
  console.log(size, others);
  class Num {
    [i: number]: string;
    length = 0;
    push(s: string) {
      this[this.length++] = s;
    }
  }
  const n = new Num();
  n.push("a");
  n.push("b");
  console.log(n[0], n[1], n.length, n);
}
class A {
  [k: string]: number;
  x = 1;
}
const a = new A();
a["y"] = 2;
console.log(a.x, a.y, Object.keys(a));
