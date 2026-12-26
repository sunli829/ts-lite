// `undefined` / `null` in slots whose type excludes them (TypeScript's
// types are not sound): every slot holds them, as in JavaScript.

class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
  norm(): number {
    return Math.abs(this.x) + Math.abs(this.y);
  }
}

const nums: number[] = [1, 2, 3];
const flags: boolean[] = [true, false];
const words: string[] = ["a", "b"];
const points: Point[] = [new Point(1, 2)];

// Out-of-bounds reads give `undefined` in every element type.
const n = nums[10];
const b = flags[5];
const w = words[7];
const p = points[3];
console.log(n, b, w, p);
console.log(nums[-1], nums[1.5], flags[-1], words[2]);
console.log("s" + n, "s" + b, "s" + w, `${n}|${b}|${w}|${p}`);
console.log(String(n), String(b), String(w));

// `undefined` in arithmetic and comparisons.
console.log(n + 1, n * 2, n < 1, n > 1, n === n, -n);
console.log(Math.max(1, n), Math.floor(n), Number.isNaN(n));

// Tests for `undefined` / `null` on non-nullable types.
console.log(n === undefined, n !== undefined, n == null, n === null);
console.log(b === undefined, w === undefined, p === undefined, p == null);
console.log(nums[0] === undefined, flags[0] === undefined, words[0] === undefined);
console.log(typeof n, typeof b, typeof w, typeof p);
console.log(typeof nums[0], typeof flags[1], typeof words[1], typeof points[0]);
console.log(typeof n === "number", typeof n === "undefined", typeof p === "object");
console.log(typeof nums[0] === "number", typeof words[0] === "string");

// `??` and `?.` on non-nullable types.
console.log(n ?? 42, b ?? "none", w ?? "none", nums[0] ?? 42);
console.log(p?.x, p?.norm(), points[0]?.x, points[0]?.norm());
console.log(w?.length, words[0]?.length, w?.toUpperCase());

// Truthiness.
console.log(n ? "yes" : "no", b ? "yes" : "no", w ? "yes" : "no", p ? "yes" : "no");
console.log(!n, !b, !w, !p, !!flags[0], !flags[1]);
if (b) {
  console.log("unreachable");
} else {
  console.log("b is falsy");
}
let count = 0;
while (flags[count]) count++;
console.log("count", count);

// Boxing into unions and `unknown`.
const u: number | string = n;
const v: unknown = b;
const items: unknown[] = [n, b, w, p, nums[0], flags[0]];
console.log(u, v, items);
console.log(typeof u, typeof v, u === undefined, v === undefined);
const back: number = u as number;
console.log(back, back === undefined);

// Arrays of missing values.
console.log([n, n], [b, b], [w], JSON.stringify([n, b, w]));
console.log([n, 1].join("-"), [b, true].join("-"), [w, "x"].join("-"));

// Non-null assertions do not check (as in TypeScript).
function find(xs: number[], x: number): number | undefined {
  for (const y of xs) if (y === x) return y;
  return undefined;
}
const found = find(nums, 9)!;
console.log(found, found === undefined, typeof found);
const maybe: Point | null = Math.random() > 2 ? new Point(0, 0) : null;
const asserted = maybe!;
console.log(asserted, asserted === null, typeof asserted);

// Missing dictionary entries.
const dict: Record<string, number> = { one: 1 };
const missing = dict["two"];
console.log(missing, missing === undefined, missing ?? 2, typeof missing);
const sdict: { [k: string]: string } = {};
console.log(sdict.nothing, sdict.nothing === undefined, sdict.nothing?.length);

// Function results and parameters.
function first(xs: boolean[]): boolean {
  return xs[0];
}
function show(flag: boolean): string {
  return flag ? "on" : flag === undefined ? "undefined" : "off";
}
console.log(first([]), show(first([])), show(first([true])), show(first([false])));
function twice(x: number): number {
  return x * 2;
}
console.log(twice(nums[9]), twice(nums[0]));

// Errors on dereferencing them.
try {
  console.log(p.x);
} catch (e) {
  console.log((e as Error).message);
}
try {
  console.log(w.length);
} catch (e) {
  console.log((e as Error).message);
}
try {
  p.norm();
} catch (e) {
  console.log((e as Error).message);
}
