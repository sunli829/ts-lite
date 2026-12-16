// `length` of strings and arrays, directly and through interfaces; arrays
// of different element types implementing the same interface.
interface HasLength {
  length: number;
}
function shrink(x: HasLength, n: number): void {
  x.length = n;
}
const a = [1, 2, 3, 4];
a.length = 3;
console.log(a.length, a);
a.length -= 1;
console.log(a);
shrink(a, 1);
console.log(a);
const s: HasLength = "abc";
console.log(s.length);
try {
  shrink(s, 1);
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
try {
  a.length = -1;
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
// Arrays have no holes: a greater length is an error.
try {
  a.length = 5;
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
interface Joinable {
  join(separator: string): string;
}
class Dog {
  toString() {
    return "dog";
  }
}
class Cat {
  toString() {
    return "cat";
  }
}
const dogs: readonly Dog[] = [new Dog()];
const items: Joinable[] = [dogs, [new Cat(), new Cat()], ["x", "y"], [1, 2]];
console.log(items.map((j) => j.join("+")).join(" | "));
const ls: HasLength[] = ["ab", [1], [true, false, true], dogs, new Array<Cat>()];
console.log(ls.map((l) => l.length).join(","));
// Arrays used as `readonly` arrays of a base class, then as interfaces.
class Animal {
  toString() {
    return "animal";
  }
}
class Puppy extends Animal {
  toString() {
    return "puppy";
  }
}
const nested: Puppy[][] = [[new Puppy()], [new Puppy(), new Puppy()]];
const ro: readonly (readonly Animal[])[] = nested;
const js: Joinable[] = [];
for (const x of ro) js.push(x);
console.log(js.map((j) => j.join("+")).join(" | "));
const rl: HasLength[] = [ro, ro[1]];
console.log(rl.map((l) => l.length).join(","));
