// What a loop over an `any` array visits is of any type, as far as the
// compiler knows. (Nothing else here gives the loop values: that would hide
// what it takes the elements for.)
class Animal {
  constructor(public name: string) {}
  speak(): string {
    return `${this.name} speaks`;
  }
}
const numbers: any = [1.5, 2.5];
for (const x of numbers) console.log(typeof x, typeof x === "number", typeof x === "string", typeof x === "object");
const animals: any = [new Animal("cat"), new Animal("dog")];
for (const x of animals) {
  const a: Animal = x;
  console.log(x instanceof Animal, a.speak(), a.name.length);
}
const mixed: any = [true, [1, 2], { a: 1 }, null, undefined, (n: number) => n + 1];
for (const x of mixed) {
  const kind = Array.isArray(x) ? "array" : x === null ? "null" : typeof x === "function" ? `function ${x(1)}` : typeof x;
  console.log(kind, x ? "yes" : "no");
}
