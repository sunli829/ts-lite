// C4a: optional properties, mixed and evolving arrays, tuples, object
// literals for unions. Output matches tsc --strict + node.

// Optional properties in object type literals.
const opt: { name?: string; age: number } = { age: 3 };
console.log(opt.name ?? "anon", opt.age, opt.name === undefined);
const named: { name?: string } = { name: "x" };
console.log(named.name || "none");

// Optional methods in interfaces.
interface Logger {
  name: string;
  log?(m: string): void;
}
const quiet: Logger = { name: "quiet" };
const loud: Logger = {
  name: "loud",
  log(m: string): void {
    console.log("loud: " + m);
  },
};
const arrow: Logger = { name: "arrow", log: (m: string) => console.log("arrow: " + m) };
for (const l of [quiet, loud, arrow]) {
  l.log?.(l.name);
  if (l.log) l.log("again");
  console.log(l.log === undefined);
}

// Arrays of mixed element types.
const mixed = [1, "a", true];
console.log(mixed, mixed.length);
const maybe: number | undefined = mixed.length > 5 ? 1 : undefined;
const holes = [maybe, 2, undefined];
console.log(holes);
const objs = [{ a: 1 }, { a: 2 }];
console.log(objs[1].a);
const spread = [...mixed, 4.5];
console.log(spread);

// Tuples.
const pair: [number, string] = [7, "seven"];
console.log(pair.length, pair[0], pair[1]);
for (const p of pair) console.log(typeof p, p);
console.log([...pair, "x"]);
const [n, s] = pair;
console.log(n + 1, s.toUpperCase());

// Evolving arrays: `[]` takes its element type from later writes.
const ev = [];
console.log(ev.length);
ev.push(1);
ev.push("two");
console.log(ev);
function evens(count: number): number[] {
  const out = [];
  for (let i = 0; i < count; i++) out.push(i * 2);
  return out;
}
console.log(evens(4));
const indexed = [];
indexed[0] = 5;
indexed[1] = 6;
console.log(indexed.reduce((a, b) => a + b, 0));
let replaced = [];
replaced = ["p", "q"];
console.log(replaced.join("-"));
function split(xs: number[]): number[] {
  const small = [];
  const big = [];
  for (const x of xs) {
    if (x < 10) small.push(x);
    else big.push({ x, half: x / 2 });
  }
  return [small.length, big.length, big[0].half];
}
console.log(split([1, 20, 3, 40]));
const upper = [];
for (const w of "a b c".split(" ")) upper.push(w.toUpperCase());
console.log(upper);
const shift = (xs: number[]) => {
  const acc = [];
  for (const x of xs) acc.push(x + 0.5);
  return acc;
};
console.log(shift([1, 2]));
const front = [];
front.unshift(3);
front.unshift(...[1, 2]);
console.log(front);

// Object literals for a union with an object type.
interface Inner {
  b: string;
}
interface Outer {
  a: number;
  inner?: Inner;
}
function make(k: number): Outer | undefined {
  return k > 0 ? { a: k, inner: { b: "in" } } : undefined;
}
console.log(make(1), make(0));
class Holder {
  v: Outer | null = null;
  set(): void {
    this.v = { a: 2, inner: { b: "held" } };
  }
}
const holder = new Holder();
holder.set();
console.log(holder.v?.inner?.b);
type Shape = { w: number; h: number } | { r: number };
const shapes: Shape[] = [{ w: 1, h: 2 }, { r: 3 }];
console.log(shapes);
