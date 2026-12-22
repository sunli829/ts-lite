// `unknown`: values are boxed and usable only after `typeof` / `instanceof`
// narrowing; the `reflect` module reads them without a static type.
import { getField, lengthOf, fieldNames, hasField, callMethod1, call1, deepEqual, inspect } from "reflect";

class Point {
  constructor(
    public x: number,
    public y: number,
    public label: string,
  ) {}
}

class Point3 extends Point {
  constructor(
    x: number,
    y: number,
    public z: boolean,
  ) {
    super(x, y, "p3");
  }
}

function describe(v: unknown): string {
  if (typeof v === "number") {
    return "number " + (v + 1);
  }
  if (typeof v === "string") {
    return "string of " + v.length;
  }
  if (typeof v === "boolean") {
    return v ? "yes" : "no";
  }
  if (v === null) {
    return "null";
  }
  if (v === undefined) {
    return "undefined";
  }
  if (v instanceof Point3) {
    return "point3 " + v.z;
  }
  if (v instanceof Point) {
    return "point " + v.label;
  }
  if (typeof v === "function") {
    return "function";
  }
  return "other " + typeof v;
}

const values: unknown[] = [1.5, 7, "abc", true, null, undefined, new Point(1, 2, "a"), new Point3(1, 2, true), [1, 2], (x: number): number => x];
for (const v of values) {
  print(describe(v));
}

// Equality with a narrowed or literal value.
const one: unknown = 1;
const word: unknown = "w";
print("" + (one === 1) + " " + (word === "w") + " " + (one === word) + " " + (one !== null));

// Reflection.
const p: unknown = new Point3(3, 4, true);
print("" + getField(p, "x") + " " + getField(p, "label") + " " + getField(p, "missing"));
print(fieldNames(p).join(",") + " " + hasField(p, "z") + " " + hasField(p, "w"));
const arr: unknown = [1, 2, 3];
print("" + lengthOf(arr) + " " + getField(arr, 1) + " " + lengthOf("hello"));
class Counter {
  count: number = 0;
  add(by: number): number {
    this.count += by;
    return this.count;
  }
}
const c: unknown = new Counter();
const m = "add";
print("" + callMethod1(c, m, 5) + " " + callMethod1(c, "add", 2));
const twice: unknown = (x: number): number => x * 2;
print("" + call1(twice, 21));
print("" + deepEqual([1, { a: "x" }], [1, { a: "x" }], true) + " " + deepEqual([1], ["1"], true) + " " + deepEqual(null, undefined, false));
print(inspect(p));
try {
  callMethod1(c, "fly", 1);
} catch (e) {
  print(e.name);
}
