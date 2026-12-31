// C7e: classes as values, `typeof C`, constructor types, `new expr(...)`,
// `instanceof expr`, and static members accessed via class values.

interface Speaker {
  speak(): string;
}

abstract class Animal implements Speaker {
  static kind = "animal";
  static created = 0;
  static nextId(): number {
    Animal.created += 1;
    return Animal.created;
  }
  name: string;
  constructor(name: string) {
    this.name = name;
  }
  abstract speak(): string;
}

class Dog extends Animal {
  static override_tag = "dog";
  static kind = "dog";
  constructor(name: string) {
    super(name);
  }
  speak(): string {
    return "woof:" + this.name;
  }
}

class Cat extends Animal {
  static kind = "cat";
  constructor(name: string) {
    super(name);
  }
  speak(): string {
    return "meow:" + this.name;
  }
}

class Counter {
  static count = 0;
  static readonly label = "ctr";
  static _step = 1;
  static get step(): number {
    return Counter._step;
  }
  static set step(v: number) {
    Counter._step = v;
  }
  static bump(n: number): number {
    Counter.count += n * Counter._step;
    return Counter.count;
  }
  value: number;
  constructor(initial: number) {
    this.value = initial;
  }
}

class Point {
  constructor(public x: number, public y: number) {}
  sum(): number {
    return this.x + this.y;
  }
}

// 1. Class assigned to variable & instantiated.
const DogCtor = Dog;
const d1 = new DogCtor("Rex");
console.log(d1.speak());

// 2. `typeof C` type annotations & live-shared static fields / accessors / methods.
function useCounter(C: typeof Counter): void {
  console.log(C.name, C.label, C.count);
  C.count = 10;
  console.log(Counter.count, C.count);
  C.count += 5;
  console.log(C.count++, ++C.count, Counter.count);
  C.step = 2;
  console.log(C.step, C.bump(3), Counter.count);
  const inst = new C(42);
  console.log(inst.value);
}
useCounter(Counter);

// 3. Constructor types `new (...) => T` and generic factory inference.
function create<T>(Ctor: new (name: string) => T, name: string): T {
  return new Ctor(name);
}
const d2 = create(Dog, "Buddy");
const c1 = create(Cat, "Mimi");
console.log(d2.speak(), c1.speak());

// 4. Interface with construct signature + static members (covariant return type).
interface AnimalCtor {
  new (name: string): Animal;
  kind: string;
  readonly name: string;
  nextId(): number;
}
function spawn(C: AnimalCtor, name: string): string {
  const id = C.nextId();
  const a = new C(name);
  return `${id}:${C.name}:${C.kind}:${a.speak()}`;
}
console.log(spawn(Dog, "Max"));
console.log(spawn(Cat, "Luna"));

// 5. `Map<string, new (name: string) => Animal>` and `new expr(...)`.
const registry = new Map<string, new (name: string) => Animal>();
registry.set("dog", Dog);
registry.set("cat", Cat);
console.log(new (registry.get("dog")!)("Fido").speak());
console.log(new (registry.get("cat")!)("Neko").speak());

// 6. Array & ternary constructor expressions + covariant interface return.
const ctors: (new (name: string) => Speaker)[] = [Dog, Cat];
for (let i = 0; i < ctors.length; i++) {
  console.log(new ctors[i]("P" + i).speak());
}
let pickDog = true;
console.log(new (pickDog ? Dog : Cat)("A").speak());
pickDog = false;
console.log(new (pickDog ? Dog : Cat)("B").speak());

// 7. Abstract class as value (`typeof Animal`, `abstract new (...) => Animal`).
function describeClass(C: typeof Animal): string {
  return `${C.name}:${C.kind}`;
}
console.log(describeClass(Animal), describeClass(Dog), describeClass(Cat));

function checkAbs(x: Speaker, C: abstract new (name: string) => Animal): boolean {
  return x instanceof C;
}
console.log(checkAbs(d1, Animal), checkAbs(d1, Dog), checkAbs(d1, Cat));
console.log(d1 instanceof DogCtor, c1 instanceof DogCtor);
console.log(d1 instanceof ctors[0], c1 instanceof ctors[1]);

// 8. Identity, `typeof`, `console.log`, `JSON.stringify`.
console.log(Dog === Dog, DogCtor === Dog, registry.get("dog") === Dog);
console.log(typeof Dog, typeof DogCtor, typeof Animal);
const anyDog: unknown = Dog;
console.log(typeof anyDog);
function maybeKind(x: typeof Dog | string): string {
  if (typeof x === "function") {
    return "fn:" + x.name;
  }
  return "str:" + x;
}
console.log(maybeKind(Dog), maybeKind("hi"));
console.log(Point);
console.log(JSON.stringify({ a: 1, c: Dog }));
console.log(JSON.stringify([Dog, 2]));

// 9. `InstanceType` and `ConstructorParameters`.
type DogInst = InstanceType<typeof Dog>;
type PointArgs = ConstructorParameters<typeof Point>;
const inst: DogInst = new Dog("Spot");
const pargs: PointArgs = [3, 4];
const pt = new Point(pargs[0], pargs[1]);
console.log(inst.speak(), pt.sum());

// 10. Closure capturing reassigned constructor variable.
let active: new (name: string) => Animal = Dog;
const makeActive = (name: string): Animal => new active(name);
console.log(makeActive("First").speak());
active = Cat;
console.log(makeActive("Second").speak());

// 11. Static inheritance directly on subclass.
console.log(Dog.name, Animal.name, Dog.nextId());
