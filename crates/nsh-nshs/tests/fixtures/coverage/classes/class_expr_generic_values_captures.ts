// Anonymous class expressions, local classes capturing reassigned outer vars,
// generic class instantiation values / typeof Generic<T>, generic fn types & `this` params.

// 1. Anonymous class expressions (inline `new (class ...)()`, returned from function, passed as arg)
const inlineObj = new (class {
  x = 40;
  add(n: number): number {
    return this.x + n;
  }
})();
print("inline:" + inlineObj.add(2));

class Base {
  greet(): string {
    return "base";
  }
}

function makeSub(tag: string): new () => Base {
  return class extends Base {
    greet(): string {
      return "sub:" + tag;
    }
  };
}
const SubCtor = makeSub("hello");
print("returned:" + new SubCtor().greet());

function instantiate(C: new (v: number) => { value: number }): number {
  return new C(7).value;
}
print(
  "arg:" +
    instantiate(
      class {
        constructor(public value: number) {}
      }
    )
);

// 2. Local class capturing reassigned outer variable (shared heap cell)
function counterFactory(): string {
  let count = 0;
  class Counter {
    inc(): number {
      count++;
      return count;
    }
    add(n: number): void {
      count += n;
    }
    get(): number {
      return count;
    }
  }
  const c1 = new Counter();
  const c2 = new Counter();
  c1.inc();
  count += 10;
  c2.add(5);
  return c1.get() + ":" + c2.get() + ":" + count;
}
print("capture:" + counterFactory());

// 3. Generic class instantiation expression (`Box<number>`) & `typeof Box<number>`
class Box<T> {
  static kind = "box";
  constructor(public value: T) {}
}
const NumBox: typeof Box<number> = Box<number>;
const nb = new NumBox(99);
print("gencls:" + nb.value + ":" + NumBox.kind);

// Defaulted generic class as typeof value
class DefBox<T = string> {
  constructor(public v: T) {}
}
const DB: typeof DefBox = DefBox<string>;
print("defcls:" + new DB("ok").v);

// 4. Generic function types in interfaces & standalone type aliases + `this` param
interface Transformer {
  id: <T>(x: T) => T;
}
class IdImpl implements Transformer {
  id<T>(x: T): T {
    return x;
  }
}
const tr: Transformer = new IdImpl();
print("genfn:" + tr.id(123) + ":" + tr.id("abc"));

type CallbackWithThis = (this: Base, x: number) => number;
const cb: CallbackWithThis = function (this: Base, x: number): number {
  return x * 2;
};
print("thisparam:" + cb(21));
