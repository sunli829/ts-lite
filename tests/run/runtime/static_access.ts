// Accesses decided at compile time, or through tables, give what those by
// name do: interface fields of classes that lay them out alike or not,
// `any` properties at one site from objects of several kinds, functions and
// type tests through `any`.
interface XY {
  x: number;
  y: string;
  on: boolean;
}
class A {
  x: number;
  y: string;
  on: boolean;
  constructor(x: number, y: string, on: boolean) {
    this.x = x;
    this.y = y;
    this.on = on;
  }
}
class B {
  extra = [1, 2, 3];
  on = false;
  y: string;
  x: number;
  constructor(y: string, x: number) {
    this.y = y;
    this.x = x;
  }
}
class C {
  on = true;
  y = "c";
  private n = 0;
  get x(): number {
    return this.n++;
  }
  set x(v: number) {
    this.n = v;
  }
}
const parsed = JSON.parse('{"x":7,"y":"json","on":true}') as XY;
const all: XY[] = [new A(1, "a", true), new B("b", 2), new C(), { on: false, x: 4, y: "lit" }, parsed];
for (let round = 0; round < 3; round++) {
  for (const v of all) {
    v.x = v.x + 1;
    v.y += round;
    v.on = !v.on;
    console.log(v.x, v.y, v.on);
  }
}

// Optional properties a class does not have.
interface Named {
  name: string;
  size?: number;
  tag?: string | null;
}
const named: Named[] = [{ name: "a" }, { name: "b", size: 0 }, { name: "c", tag: null }, { size: 2, name: "d", tag: "t" }];
for (const n of named) console.log(n.name, n.size, n.tag);

// Unions told apart by a literal.
type Shape = { kind: "circle"; r: number } | { kind: "rect"; w: number; h: number } | { kind: "none" };
const area = (s: Shape): number => (s.kind === "circle" ? s.r * s.r * 3 : s.kind === "rect" ? s.w * s.h : 0);
const shapes: Shape[] = [{ kind: "circle", r: 2 }, { kind: "rect", w: 2, h: 5 }, { kind: "none" }];
console.log(shapes.map(area).join());

// One `any` site, many kinds of objects.
const dict: Record<string, number> = { x: 11, length: 5 };
const grown: any = {};
Object.defineProperty(grown, "x", { get: () => 12, enumerable: true });
const things: any[] = [new A(1, "a", true), new B("b", 2), new C(), { x: "str" }, { y: 1 }, JSON.parse('{"x":[1]}'), dict, grown, "text", [1, 2], 5, true];
for (let round = 0; round < 2; round++) {
  for (const t of things) console.log(t.x, t.length, typeof t, typeof t === "object", typeof t === "string");
}
for (const t of [null, undefined] as any[]) {
  try {
    console.log(t.x);
  } catch (e) {
    console.log(e instanceof TypeError, typeof t);
  }
}

// By a name known only at run time.
for (const k of ["x", "y", "on", "none"]) console.log(things[0][k], things[2][k]);

// Calls: of methods and of functions in properties, with too few and too
// many arguments.
class M {
  base = 10;
  add(a: number, b?: number): number {
    return this.base + a + (b ?? 100);
  }
  rest(first: string, ...more: any[]): string {
    return first + more.length;
  }
}
const m: any = new M();
console.log(m.add(1), m.add(1, 2), m.add(1, 2, 3), m.rest("r"), m.rest("r", 1, 2));
const holder: any = { f: (a: number): number => a * 2 };
console.log(holder.f(4), holder.f(4, 5));

// A function comes back from `any` as itself.
type F = (a: number) => number;
const inc: F = (a) => a + 1;
const boxed: any = inc;
const back: F = boxed;
const cast = boxed as F | undefined;
console.log(back === inc, cast === inc, back(1), typeof boxed === "function", typeof boxed === "object");
const thunk: any = (): number => 5;
const general: () => any = thunk;
console.log(general());

// Instances of generic classes.
class Box<T> {
  v: T;
  constructor(v: T) {
    this.v = v;
  }
}
class NumBox extends Box<number> {}
const isBox = (v: unknown): boolean => v instanceof Box;
const local = (): boolean => (new Box("s") as unknown) instanceof Box;
console.log(isBox(new Box(1)), isBox(new NumBox(1)), isBox(new A(1, "", true)), isBox(null), local());
console.log((new Box(1) as unknown) instanceof NumBox);

// `pop` of every kind of element.
const nums = [1, 2];
const strs = ["a"];
const flags = [true, false];
console.log(nums.pop(), nums.pop(), nums.pop(), nums.length, strs.pop(), strs.pop(), flags.pop(), flags.pop(), flags.pop());

// Rest parameters of methods, and of functions in properties, called
// through `any` and through an interface.
interface Joins {
  join(first: string, ...more: number[]): string;
  name?: string;
}
class Joiner {
  join(first: string, ...more: number[]): string {
    return first + more.length + "/" + more.join();
  }
}
const joiners: any[] = [
  new Joiner(),
  { join: (first: string, ...more: number[]): string => first + more.length + "/" + more.join() },
  JSON.parse('{"name":"d"}'),
  { name: "n", join: (first: string, ...more: number[]): string => first + more.length + "/" + more.join() },
];
Object.defineProperty(joiners[2], "join", { value: joiners[1].join, enumerable: true });
for (const j of joiners) {
  const typed = j as Joins;
  console.log(j.join("a", 1, 2), j.join("a"), typed.join("a", 1, 2), typed.join("b"));
}

// The expected type of a generic call is a union.
interface Row {
  line: number;
  notes: string[];
}
const rows = (on: boolean): Row[] | Promise<Row[]> => (on ? [] : [1, 2].map((line) => ({ line, notes: [] })));
const got = rows(false);
console.log(got instanceof Promise ? -1 : got.length);
