// An array literal of a class and its subclasses has the base element
// type; a union of subclass references is a base class reference.
class Animal {
  constructor(public name: string) {}
}
class Dog extends Animal {
  bark(): string {
    return this.name + " barks";
  }
}
class Puppy extends Dog {}
function names<T extends Animal>(xs: readonly T[]): string {
  return xs.map((x) => x.name).join(",");
}
const zoo = [new Dog("rex"), new Animal("cat"), new Puppy("bit")];
zoo.push(new Animal("cow"));
console.log(names(zoo), zoo.length);
function pick(flag: boolean): Dog | Puppy {
  return flag ? new Dog("a") : new Puppy("b");
}
const d: Dog = pick(false);
const a: Animal = pick(true);
console.log(d.bark(), a.name);
