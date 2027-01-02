// Objects of many instances of one generic class, and of classes that extend
// them, used as another instance: each use goes on by the object's class.
class Box<T> {
  constructor(public value: T) {}
  get(): T {
    return this.value;
  }
  put(value: T): void {
    this.value = value;
  }
  describe(): string {
    return `Box(${String(this.value)})`;
  }
}
class Named extends Box<string> {
  describe(): string {
    return `Named(${this.value})`;
  }
}
class Twice extends Named {
  get(): string {
    return this.value + this.value;
  }
}
class Counted extends Box<number> {
  reads = 0;
  get(): number {
    this.reads++;
    return this.value * 10;
  }
}
type Point = { x: number };
type Pair = [number, string];

const boxes: Box<any>[] = [
  new Box<number>(1),
  new Box<string>("two"),
  new Box<boolean>(true),
  new Box<Point>({ x: 4 }),
  new Box<Pair>([5, "five"]),
  new Box<number[]>([6, 6]),
  new Box<string | null>(null),
  new Box<() => number>(() => 8),
  new Box<any>("any"),
  new Named("nine"),
  new Twice("ten"),
  new Counted(11),
];

const read = (b: Box<any>): string => {
  const v: unknown = b.get();
  return typeof v === "function" ? `f ${(v as () => number)()}` : JSON.stringify(v);
};
for (const b of boxes) console.log(typeof b.value === "function" ? "a function" : b.describe(), read(b), typeof b.value);

// Written and read again in a loop long enough for native code.
let total = 0;
for (let i = 0; i < 5000; i++) {
  const b = boxes[i % boxes.length];
  const before: any = b.value;
  b.put(before);
  b.value = before;
  total += typeof b.get() === "number" ? 1 : typeof b.get() === "string" ? 100 : 0;
}
console.log(total, (boxes[11] as Counted).reads);

// What is none, and errors thrown by what a use goes on to.
const at = (i: number): Box<any> => boxes[i];
for (const i of [10, 99]) {
  try {
    console.log(i, at(i).get());
  } catch (e) {
    console.log(i, e instanceof TypeError);
  }
}
const maybe = (b: Box<any> | undefined): string => b?.describe() ?? "none";
console.log(maybe(boxes[1]), maybe(undefined));

// Loops long enough for native code to take over within them, of methods that
// start with one.
class Queue<T> {
  constructor(public value: T, public left: number) {}
  count(n: number): number {
    while (n > 0) n -= 1;
    return n;
  }
  drain(): number {
    while (this.step()) {}
    return typeof this.value === "string" ? 1 : 2;
  }
  step(): boolean {
    this.left -= 1;
    return this.left > 0;
  }
}
const queues: Queue<any>[] = [
  new Queue<any>(0, 1),
  new Queue<number>(1, 100000),
  new Queue<string>("x", 100000),
  new Queue<boolean>(true, 100000),
  new Queue<Point>({ x: 1 }, 100000),
  new Queue<Pair>([1, "y"], 100000),
];
console.log(queues.map((q) => `${q.count(100000)} ${q.drain()} ${q.left}`).join(", "));

// Generators of many types through one that takes any.
function* numbers(n: number): Generator<number> {
  for (let i = 0; i < n; i++) yield i;
}
function* words(): Generator<string, number> {
  yield "a";
  yield "b";
  return 3;
}
function* points(): Generator<Point> {
  yield { x: 1 };
}
function* pairs(): Generator<Pair, void, string> {
  const given = yield [1, "x"];
  yield [2, given ?? "nothing"];
}
function* flags(): Generator<boolean> {
  try {
    yield true;
    yield false;
  } finally {
    console.log("closed");
  }
}
function* maybes(): Generator<string | undefined> {
  yield undefined;
  yield "m";
}
function collect(g: Generator<any, any, any>, most: number): string {
  const out: unknown[] = [];
  for (const x of g) {
    out.push(x === undefined ? "undefined" : x);
    if (out.length === most) break;
  }
  return JSON.stringify(out);
}
const all: Generator<any, any, any>[] = [numbers(3), words(), points(), pairs(), flags(), maybes()];
for (const g of all) console.log(collect(g, 9));
console.log(collect(flags(), 1), collect(numbers(5), 2));
