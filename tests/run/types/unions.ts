// Nullable types, unions, narrowing and optional chaining.
class Node {
  next: Node | null = null;
  constructor(public value: number) {}
}
let head: Node | null = null;
for (let i: number = 1; i <= 5; i++) {
  const n = new Node(i);
  n.next = head;
  head = n;
}
let sum: number = 0;
let cur = head;
while (cur !== null) {
  sum += cur.value;
  cur = cur.next;
}
print("list sum " + sum);

function find(list: Node | null, v: number): Node | null {
  let c = list;
  while (c !== null) {
    if (c.value === v) {
      return c;
    }
    c = c.next;
  }
  return null;
}
const f3 = find(head, 3);
print(`find ${f3 !== null ? f3.value : -1} ${find(head, 9) === null}`);

// Narrowing after an early return.
function len(s: string | null): number {
  if (s === null) {
    return -1;
  }
  return s.length;
}
print(`len ${len("abc")} ${len(null)}`);

// `??` and `?.`
const maybe: string | null = null;
print("default " + (maybe ?? "none"));
print(`chain ${head?.value} ${find(head, 9)?.value} ${find(head, 9)?.value ?? 0}`);

// Optional parameters.
function greet(name: string, title?: string): string {
  return title === undefined ? "hi " + name : "hi " + title + " " + name;
}
print(greet("ann") + ", " + greet("bob", "dr"));

// Unions of primitives narrowed with `typeof`.
function show(x: number | string | boolean): string {
  if (typeof x === "number") {
    return "num " + (x + 1);
  }
  if (typeof x === "string") {
    return "str " + x.length;
  }
  return "bool " + x;
}
print(`${show(41)} ${show("hey")} ${show(true)}`);

// `instanceof` narrowing on class unions.
class Cat {
  meow(): string {
    return "meow";
  }
}
class Dog {
  bark(): string {
    return "woof";
  }
}
function speak(a: Cat | Dog): string {
  return a instanceof Cat ? a.meow() : a.bark();
}
print(speak(new Cat()) + " " + speak(new Dog()));

// Value equality and truthiness of unions.
function same(a: number | string, b: number | string): boolean {
  return a === b;
}
print(`eq ${same(5, 5)} ${same(5, "5")} ${same("5", "5")} ${same(1, 2)}`);
function truthy(x: number | string | null): string {
  return x ? "T" : "F";
}
print(truthy(0) + truthy(1) + truthy("") + truthy("a") + truthy(null));

// Optional properties.
interface Opts {
  name: string;
  size?: number;
}
const o1: Opts = { name: "a" };
const o2: Opts = { name: "b", size: 3 };
function sz(o: Opts): number {
  return o.size ?? 10;
}
print(`opts ${sz(o1)} ${sz(o2)}`);

// Narrowed fields of `this`.
class Holder {
  item: string | null = null;
  describe(): string {
    if (this.item !== null) {
      return "item " + this.item.length;
    }
    return "empty";
  }
}
const h = new Holder();
print(h.describe());
h.item = "abcd";
print(h.describe());

// A conditional with branches of different types is a union.
const mixed = sum > 10 ? "big" : 0;
print("mixed " + typeof mixed + " " + mixed);

const arr: (string | null)[] = ["a", null, "ccc"];
let count = 0;
for (const s of arr) {
  if (s !== null) {
    count += s.length;
  }
}
const vals: (number | string | null)[] = [1, "s", null];
let tags = "";
for (const v of vals) {
  tags += typeof v + " ";
}
print(`arr ${count} tags ${tags}`);

const nn: string | null = "x";
print("non-null " + nn!.length);
function nothing(): string | null {
  return null;
}
print("never printed " + nothing()!.length);
