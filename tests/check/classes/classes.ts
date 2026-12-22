abstract class Animal {
  abstract speak(): string;
  private secret: number = 1;
  protected age: number = 0;
}

class Dog extends Animal {
  speak(): string {
    return "woof" + this.age;
  }
}

class Cat extends Animal {}

const a = new Animal();
const d = new Dog();
print("" + d.secret);
print("" + d.age);
d.bark();

class Point {
  readonly x: number;
  y: number = 0;
  z: number;
  constructor(x: number) {
    this.x = x;
  }
}
const p = new Point(1);
p.x = 2;
const q = new Point("1");

class Base {
  constructor(public v: number) {}
}
class Derived extends Base {
  constructor() {
    print("no super");
  }
}

function f(): void {
  print("" + this);
}

class Bad extends Missing {}
const n: Point = new Dog();
