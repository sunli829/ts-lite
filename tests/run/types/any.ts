// `any` and `unknown`: boxing, checked conversions, narrowing, dynamic
// property reads and operators.

class Point {
  constructor(
    public x: number,
    public y: i32,
    public label: string,
  ) {}
}

class Point3 extends Point {
  constructor(
    x: number,
    y: i32,
    public z: boolean,
  ) {
    super(x, y, "p3");
  }
}

function describe(v: any): string {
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
  if (v instanceof Point) {
    return "point " + v.label;
  }
  return "other " + typeof v;
}

const values: any[] = [1.5, i32(7), "abc", true, null, new Point(1, 2, "a"), [1, 2]];
for (const v of values) {
  print(describe(v));
}

// Checked conversions.
const a: any = i32(41);
const n: number = a;
const i: i32 = a;
const b: u8 = a;
print("" + (n + 0.5) + " " + (i + 1) + " " + b);
const s: any = "text";
const t: string = s;
print(t + "!");
const p: any = new Point3(3, 4, true);
const q: Point = p;
print(q.label + " " + q.x);
const maybe: number | null = a;
const nothing: any = null;
const none: number | null = nothing;
print("" + maybe + " " + none);
try {
  const bad: string = a;
  print("unreachable " + bad);
} catch (e) {
  print(e.name + ": " + e.message);
}
try {
  const plain: any = new Point(0, 0, "plain");
  const bad: Point3 = plain;
  print("unreachable " + bad.z);
} catch (e) {
  print(e.name + ": " + e.message);
}

// Dynamic property reads.
print("" + p.x + " " + p.y + " " + p.z + " " + p.label + " " + p.missing);
const arr: any = [1, 2, 3];
const str: any = "hello";
print("" + arr.length + " " + str.length);
try {
  print("" + nothing.x);
} catch (e) {
  print(e.name + ": " + e.message);
}

// Operators.
const one: any = 1;
const two: any = i32(2);
const word: any = "w";
print("" + (one + two) + " " + (one + word) + " " + (word + two) + " " + (one + null));
print("" + (two * 3) + " " + (10 - two) + " " + (one < two) + " " + (word < "x"));
print("" + (one === 1) + " " + (two === 2) + " " + (word === "w") + " " + (one === word));
print(`template ${p.label} ${one}`);
let truthy = "";
const mixed: any[] = [0, 1, "", "x", null, false, true];
for (const v of mixed) {
  truthy += v ? "T" : "F";
}
print(truthy);

// `unknown` must be narrowed.
function size(u: unknown): number {
  if (typeof u === "string") {
    return u.length;
  }
  if (u instanceof Point) {
    return u.x;
  }
  return -1;
}
print("" + size("four") + " " + size(new Point(9, 0, "")) + " " + size(3));

// Calls, method calls and property writes through `any`.
class Counter {
  count: i32 = 0;
  name: string = "c";
  constructor() {}
  add(by: i32): i32 {
    this.count += by;
    return this.count;
  }
  greet(other: string): string {
    return this.name + " greets " + other;
  }
  reset(): void {
    this.count = 0;
  }
}
const c: any = new Counter();
print("" + c.add(5) + " " + c.add(2.0) + " " + c.greet("you"));
c.name = "counter";
c.count = 40;
print("" + c.add(2) + " " + c.greet("me") + " " + c.reset() + " " + c.count);
const twice: any = (x: number): number => x * 2;
const hello: any = (s: string): string => "hello " + s;
print("" + twice(21) + " " + hello("any"));
function apply(f: any, x: any): any {
  return f(x);
}
print("" + apply(twice, 4) + " " + apply(hello, "there"));
for (const bad of ["c.add(\"x\")", "c.fly()", "c.extra = 1", "c.count = \"no\"", "twice()", "c(1)"]) {
  try {
    if (bad == "c.add(\"x\")") {
      c.add("x");
    } else if (bad == "c.fly()") {
      c.fly();
    } else if (bad == "c.extra = 1") {
      c.extra = 1;
    } else if (bad == "c.count = \"no\"") {
      c.count = "no";
    } else if (bad == "twice()") {
      twice();
    } else {
      c(1);
    }
    print(bad + ": no error");
  } catch (e) {
    print(bad + ": " + e.name + ": " + e.message);
  }
}

// Arrays through `any`.
const nums: any = [1.5, 2.5];
const ints: any = [i32(1), i32(2)];
const names: any = ["a", "b"];
print("" + nums[0] + " " + (ints[1] + 1) + " " + names[1] + " " + nums.length);
nums[1] = 10;
nums[2] = i32(3);
ints[0] = 7.9;
print("" + nums[1] + " " + nums[2] + " " + nums.length + " " + ints[0]);
const back: number[] = nums;
const backNames: string[] = names;
const anyList: any[] = [1, "x"];
const asAny: any = anyList;
const again: any[] = asAny;
print("" + back[2] + " " + backNames[0] + " " + again.length);
const pointList: Point[] = [new Point3(1, 2, false), new Point(3, 4, "q")];
const mixedPoints: any = pointList;
const pts: Point[] = mixedPoints;
print("" + pts.length + " " + pts[1].label);
for (const bad of ["ints as number[]", "names[0] = 1", "nums[9]", "mixed as Point3[]", "str[0]"]) {
  try {
    if (bad == "ints as number[]") {
      const x: number[] = ints;
      print("" + x.length);
    } else if (bad == "names[0] = 1") {
      names[0] = 1;
    } else if (bad == "nums[9]") {
      print("" + nums[9]);
    } else if (bad == "mixed as Point3[]") {
      const x: Point3[] = mixedPoints;
      print("" + x.length);
    } else {
      print("" + str[0]);
    }
    print(bad + ": no error");
  } catch (e) {
    print(bad + ": " + e.name + ": " + e.message);
  }
}
