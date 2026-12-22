// An array of subtypes used as an array of a supertype is the same array
// (as in TypeScript); a value written through it that is not of the
// array's own element type is a TypeError (TypeScript accepts it).
class Animal { constructor(public name: string) {} }
class Dog extends Animal { bark(): string { return this.name + " woof"; } }
class Cat extends Animal { meow(): string { return this.name + " meow"; } }
const dogs: Dog[] = [new Dog("a"), new Dog("b")];
const animals: Animal[] = dogs;
console.log(animals.length, animals[0].name);
animals[1] = new Dog("c");
console.log(dogs[1].bark());
try {
  animals[0] = new Cat("x");
} catch (e) {
  console.log(String(e));
}
try {
  animals.push(new Cat("y"));
} catch (e) {
  console.log(String(e));
}
console.log(dogs.length, dogs[0].bark());
const pair: [Dog, Cat] = [new Dog("d"), new Cat("e")];
const zoo: Animal[] = pair;
zoo[0] = new Dog("f");
try {
  zoo[1] = new Dog("g");
} catch (e) {
  console.log(String(e));
}
console.log(pair[0].bark(), pair[1].meow());
zoo.push(new Cat("h"));
console.log(zoo.length);
interface Named { name: string }
const ns: Named[] = dogs;
ns[0] = new Dog("z");
try { ns[0] = { name: "plain" }; } catch (e) { console.log(String(e)); }
console.log(dogs[0].bark());
// Elements read by name: a tuple of object types as an array of a union.
type Step = { tx: number | Animal } | { ty: number | Animal } | { s: number };
const motion: [{ tx: Dog }, { ty: Cat }] = [{ tx: new Dog("m") }, { ty: new Cat("n") }];
const steps: string | Step[] | undefined = motion;
console.log(typeof steps === "string" || steps === undefined ? 0 : steps.length);
