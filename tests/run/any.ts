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
