class Animal { constructor(public name: string) {} }
class Dog extends Animal {}
const ro: readonly number[] = [1, 2];
ro[0] = 5;
ro.push(3);
ro.sort();
ro.length = 0;
const m: number[] = ro;
const dogs: Dog[] = [new Dog("a")];
const as: Animal[] = dogs;
// (An array of subclasses is an array of their base class, writes through
// it checked at run time; numbers have another representation.)
const words: string[] = ["a"];
const mixed: (string | number)[] = words;
