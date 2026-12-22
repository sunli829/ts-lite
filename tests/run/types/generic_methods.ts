// Generic methods: inferred and explicit type arguments, overrides,
// `super`, static, and in generic classes.

class Box<T> {
  constructor(public value: T) {}
  map<U>(f: (x: T) => U): Box<U> {
    return new Box<U>(f(this.value));
  }
  pair<U>(other: U): string {
    return "" + this.value + "&" + other;
  }
}

const b = new Box<number>(20);
const s = b.map((x: number): string => "n" + x);
print(s.value);
print("" + b.map((x) => x * 2).map((x) => x + 1).value);
print(b.pair<string>("x") + " " + b.pair(true));

class Printer {
  show<T>(x: T): string {
    return "printer:" + x;
  }
  twice<T>(x: T): string {
    return this.show(x) + "|" + this.show<T>(x);
  }
  static wrap<T>(x: T): T[] {
    return [x, x];
  }
}
class Loud extends Printer {
  show<T>(x: T): string {
    return "LOUD:" + super.show(x);
  }
}
const ps: Printer[] = [new Printer(), new Loud()];
for (const p of ps) {
  print(p.twice(1) + " " + p.twice("a"));
}
print("" + Printer.wrap<number>(3).length + " " + Printer.wrap("q")[1]);

// A subclass declared after the method was instantiated.
class Quiet extends Printer {
  show<T>(x: T): string {
    return "quiet";
  }
}
const q: Printer = new Quiet();
print(q.twice(5));

// Constraints.
interface Named {
  name: string;
}
class Greeter {
  greet<N extends Named>(n: N): string {
    return "hi " + n.name;
  }
}
class Dog {
  constructor(public name: string) {}
}
print(new Greeter().greet(new Dog("rex")));
