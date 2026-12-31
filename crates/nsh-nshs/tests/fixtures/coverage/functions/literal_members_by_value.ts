// Object literals whose members are named by values.
export {};
class P {
  a = 1;
}
const S = Symbol("s");
{
  const o = {
    a: 3,
    [S](this: {
      a: number;
    }) {
      return this.a;
    },
    [S.description!]: 3
  };
  console.log(o[S](), Object.keys(o));
}
{
  const k = "z";
  const o = {
    a: 3,
    [k]() {
      return this.a;
    },
    get [(k + "q") as "zq"]() {
      return this.a + 1;
    }
  };
  console.log(o.z(), o.a);
}
{
  const k = "z";
  const o = {
    a: 3,
    get [k]() {
      return this.a;
    },
    set [k](v: number) {
      this.a = v;
    }
  };
  o.z = 5;
  console.log(o.z, o);
}
{
  const k = "z" as string;
  const o: Record<string, () => number> = {
    a: () => 3,
    [k + 1]() {
      return this.a() + 1;
    }
  };
  console.log(o[k + 1](), Object.keys(o));
}
{
  let k = "z" + Math.floor(1.5);
  const o: any = {
    a: 3,
    get [k]() {
      return this.a;
    },
    set [k](v: number) {
      this.a = v;
    },
    b: 4
  };
  console.log(o[k]);
  o[k] = 9;
  console.log(o[k], o.a, o, Object.keys(o), JSON.stringify(o));
}
{
  let k = "z" + Math.floor(1.5);
  const o = {
    a: 3,
    [k]: 1,
    get [k + "g"]() {
      return this.a;
    },
    ...{ q: 5 }
  };
  console.log(o[k + "g"], o.a, o, k in o, o.q);
  const c = { ...o };
  console.log(c);
}
{
  let k = "w" + Math.floor(1.5);
  interface I {
    a: number;
    m(): number;
    [k: string]: unknown;
  }
  const o: I = {
    a: 3,
    m() {
      return this.a * 2;
    },
    get [k]() {
      return this.a + 7;
    },
    [k + 1]() {
      return this.a;
    }
  };
  console.log(o.m(), o[k], (o[k + 1] as () => number)());
  o.a = 5;
  console.log(o[k], o.m(), (o[k + 1] as () => number)());
}
{
  const o: any = {};
  o.a = 1;
  o.b = 2;
  Object.defineProperty(o, "a", { value: 5 });
  console.log(o, Object.keys(o));
  Object.defineProperty(o, "c", {
    value: 5,
    configurable: true
  });
  console.log(Object.keys(o), o.c);
  Object.defineProperty(o, "c", {
    value: 6,
    configurable: true
  });
  console.log(Object.keys(o), o.c);
}
{
  const o: any = {};
  Object.defineProperty(o, "g", {
    get: () => 4,
    configurable: true,
    enumerable: true
  });
  let set = 0;
  Object.defineProperty(o, "g", { set: (v: number) => {
    set = v;
  } });
  o.g = 8;
  console.log(o.g, set, o);
}
{
  const k = "m" + 1;
  const o: any = {
    a: 3,
    async [k]() {
      await null;
      return this.a;
    },
    *[k + 1]() {
      yield this.a;
    },
    [k + 2]: function() {
      return this.a;
    },
    [k + 3]: () => 1
  };
  console.log(await o[k](), [...o[k + 1]()], o[k + 2](), o[k + 3](), Object.keys(o));
}
{
  const mk = (k: string) => ({
    n: 1,
    [k]() {
      this.n++;
      return this;
    }
  });
  const o = mk("inc");
  (o.inc as any)();
  console.log(o.n);
}
{
  const r: Record<string, number> = { a: 1 };
  Object.defineProperty(r, "x", {
    value: 5,
    enumerable: true
  });
  console.log(r.x, r);
  Object.defineProperties(r, { y: {
    value: 7,
    enumerable: true
  } });
  console.log(r);
}
{
  const F = Symbol.for("ff");
  const o = {
    [F]() {
      return 1;
    },
    n: 2,
    [Symbol.iterator]: function* () {
      yield 4;
    }
  };
  console.log(o[F](), [...o]);
}
