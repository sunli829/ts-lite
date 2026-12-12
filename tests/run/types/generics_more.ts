// Type parameter defaults (of classes, interfaces, aliases, functions).

class Box<T = i32> {
  constructor(public value: T) {}
}
const a: Box = new Box<i32>(7);
const b = new Box<string>("s");
print("" + a.value + " " + b.value);

class Pair<A, B = A[]> {
  constructor(
    public first: A,
    public rest: B,
  ) {}
}
const p = new Pair<string>("x", ["y", "z"]);
print(p.first + " " + p.rest.length);

interface Wrapper<T = string> {
  item: T;
}
const w: Wrapper = { item: "wrapped" };
const wn: Wrapper<number> = { item: 2.5 };
print(w.item + " " + wn.item);

type List<T = boolean> = T[];
const flags: List = [true, false];
print("" + flags.length);

function make<T = string>(n: i32): T[] {
  const out: T[] = [];
  return out;
}
const empty = make(3);
empty.push("pushed");
print(empty[0]);

function first<T, U = T>(x: T, y?: U): T {
  return x;
}
print("" + first(9));

