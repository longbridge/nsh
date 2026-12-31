// Interface properties implemented by class/object accessors,
// abstract class properties, optional interface methods, and method intersections.

// 1. Accessor-backed interface properties + plain fields + object literals with get/set
interface Box {
  val: number;
}

class AccessorBox implements Box {
  private _v = 10;
  get val(): number {
    return this._v;
  }
  set val(n: number) {
    this._v = n * 2;
  }
}

class FieldBox implements Box {
  constructor(public val: number) {}
}

const litPlain: Box = { val: 3 };
let backing = 5;
const litAcc: Box = {
  get val() {
    return backing;
  },
  set val(n) {
    backing = n + 100;
  },
};

const boxes: Box[] = [new AccessorBox(), new FieldBox(20), litPlain, litAcc];
const beforeVals: number[] = [];
const afterVals: number[] = [];
for (const b of boxes) {
  beforeVals.push(b.val);
  b.val = 7;
  afterVals.push(b.val);
}
print("before:" + beforeVals.join(","));
print("after:" + afterVals.join(","));

// Readonly interface implemented by getter-only class & object literal
interface Named {
  readonly title: string;
}
class Book implements Named {
  get title(): string {
    return "TSLite";
  }
}
const roLit: Named = {
  get title() {
    return "ObjLit";
  },
};
const namedList: Named[] = [new Book(), roLit, { title: "Plain" }];
print("named:" + namedList.map((n) => n.title).join(","));

// 2. Abstract properties & abstract accessors
abstract class Base {
  abstract readonly id: number;
  abstract label: string;
  describe(): string {
    return this.id + ":" + this.label;
  }
}

class FieldSub extends Base {
  readonly id = 1;
  label = "field";
}

class ParamSub extends Base {
  constructor(readonly id: number, public label: string) {
    super();
  }
}

class AccSub extends Base {
  private _lbl = "acc";
  get id(): number {
    return 3;
  }
  get label(): string {
    return this._lbl;
  }
  set label(s: string) {
    this._lbl = s.toUpperCase();
  }
}

const subs: Base[] = [new FieldSub(), new ParamSub(2, "param"), new AccSub()];
for (const s of subs) {
  s.label = s.label + "!";
}
print("abs:" + subs.map((s) => s.describe()).join(" | "));

// 3. Optional interface methods implemented by real class methods or omitted
interface Plugin {
  name: string;
  run?(x: number): string;
}

class ActivePlugin implements Plugin {
  name = "active";
  private mult = 3;
  run(x: number): string {
    return this.name + ":" + (x * this.mult);
  }
}

class PassivePlugin implements Plugin {
  name = "passive";
}

const litPlugin: Plugin = {
  name: "lit",
  run: (x: number) => "lit:" + (x + 1),
};

const plugins: Plugin[] = [new ActivePlugin(), new PassivePlugin(), litPlugin];
const pluginOut: string[] = [];
for (const p of plugins) {
  if (p.run !== undefined) {
    pluginOut.push(p.run(10));
  } else {
    pluginOut.push(p.name + ":none");
  }
}
print("plugins:" + pluginOut.join(" | "));

// 4. An interface extending interfaces with methods (instead of an
// intersection)
interface Reader {
  read(): string;
}
interface Writer {
  write(s: string): void;
}
interface ReadWriter extends Reader, Writer {}

class BufferRW implements Reader, Writer {
  private data = "";
  read(): string {
    return this.data;
  }
  write(s: string): void {
    this.data += s;
  }
}

function useRW(rw: ReadWriter): string {
  rw.write("hello");
  rw.write("!");
  return rw.read();
}
print("rw:" + useRW(new BufferRW()));
