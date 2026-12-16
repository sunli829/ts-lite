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
