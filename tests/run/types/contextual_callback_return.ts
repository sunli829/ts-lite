// The expected type of a generic call gives the type parameters the
// callbacks return (TypeScript infers them from the callback and relies on
// array covariance; ts-lite converts each returned value instead).
class Animal {
  name() {
    return "animal";
  }
}
class Dog extends Animal {
  name() {
    return "dog";
  }
}
interface Named {
  name(): string;
}
interface Joinable {
  join(separator: string): string;
}
const dogs = [new Dog(), new Dog()];
const animals: Animal[] = dogs.map((d) => d);
animals.push(new Animal());
console.log(animals.map((a) => a.name()).join(","));
const named: Named[] = dogs.map((d) => d);
console.log(named.map((n) => n.name()).join(","));
const mixed: (number | string)[] = [1, 2].map((x) => x * 10);
mixed.push("x");
console.log(mixed.join(","));
const joinables: Joinable[] = [1, 2].map((x) => [x, x]);
console.log(joinables.map((j) => j.join("+")).join(" "));
const ro: readonly (readonly Animal[])[] = [dogs];
const fromRo: Joinable[] = ro.map((x) => x);
console.log(fromRo.length);
function make<T>(f: () => T): T {
  return f();
}
const n: Named = make(() => new Dog());
console.log(n.name());
