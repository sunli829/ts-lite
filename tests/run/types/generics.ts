// Generics: functions, classes, interfaces and aliases (monomorphized).
function identity<T>(x: T): T {
  return x;
}
print(`${identity(5)} ${identity("s")} ${identity<number>(7)} ${identity(true)}`);

function first<T>(xs: T[]): T {
  return xs[0];
}
print(first(["a", "b"]) + first([10, 20]));

function map<T, U>(xs: T[], f: (x: T) => U): U[] {
  const out: U[] = [];
  for (const x of xs) {
    out.push(f(x));
  }
  return out;
}
const lens = map(["one", "three"], (s) => s.length);
const labels = map([1, 2, 3], (n) => "n" + n);
print(`map ${lens[0]} ${lens[1]} ${labels[2]}`);

function reduce<T, A>(xs: T[], init: A, f: (acc: A, x: T) => A): A {
  let acc = init;
  for (const x of xs) {
    acc = f(acc, x);
  }
  return acc;
}
print("sum " + reduce([1, 2, 3, 4], 0, (a, x) => a + x));
print("joined " + reduce(["a", "b", "c"], "", (a, x) => a + x));

function count<T>(xs: T[], n: number): number {
  return n >= xs.length ? 0 : 1 + count(xs, n + 1);
}
print("count " + count(["x", "y", "z"], 0));

class Stack<T> {
  private items: T[] = [];
  push(x: T): void {
    this.items.push(x);
  }
  pop(): T {
    return this.items.pop()!;
  }
  peek(): T {
    return this.items[this.items.length - 1];
  }
  size(): number {
    return this.items.length;
  }
}
const s = new Stack<string>();
s.push("a");
s.push("b");
const ns = new Stack<number>();
ns.push(1.5);
print(`stack ${s.pop()} ${s.size()} ${ns.peek()}`);

class Pair<A, B> {
  constructor(public first: A, public second: B) {}
  swap(): Pair<B, A> {
    return new Pair(this.second, this.first);
  }
}
const p = new Pair(1, "x");
const q = p.swap();
print(`pair ${q.first} ${q.second} ${q.swap().first}`);

class Box<T> {
  constructor(public value: T) {}
  get(): T {
    return this.value;
  }
}
class LabeledBox<T> extends Box<T> {
  constructor(value: T, public label: string) {
    super(value);
  }
  describe(): string {
    return this.label + "=" + this.value;
  }
}
class IntBox extends Box<number> {
  twice(): number {
    return this.value * 2;
  }
}
print(`${new LabeledBox(42, "answer").describe()} intbox ${new IntBox(21).twice()}`);

interface Container<T> {
  value: T;
}
type Mapper<T, U> = (x: T) => U;
const square: Mapper<number, number> = (x) => x * x;
const c: Container<string> = { value: "hello" };
function unwrap<T>(c: Container<T>): T {
  return c.value;
}
print(`${square(9)} ${c.value} ${unwrap(c)}`);

interface HasName {
  name: string;
}
function greet<T extends HasName>(x: T): string {
  return "hi " + x.name;
}
class Person {
  constructor(public name: string) {}
}
print(greet(new Person("ann")) + ", " + greet({ name: "bob" }));

const nested = new Stack<Stack<number>>();
const inner = new Stack<number>();
inner.push(7);
nested.push(inner);
print("nested " + nested.peek().peek());
