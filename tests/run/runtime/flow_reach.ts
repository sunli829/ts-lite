// Code that cannot run is cut, and one dynamic operation may become several
// static ones: checks, conversions and boxes stay where they are needed.
function attempt(what: string, f: () => unknown): void {
  try {
    console.log(what, String(f()));
  } catch (e) {
    console.log(what, (e as Error).name, (e as Error).message);
  }
}

// Only `null` or `undefined` gets there.
interface Point {
  x: number;
  y?: number;
}
let nothing: Point | null = null;
let absent: Point | undefined;
attempt("null", () => nothing!.x);
attempt("undefined", () => absent!.x);
const none: any = null;
attempt("any null", () => none.x);
attempt("any null call", () => none.f());
function onlyNull(p: Point | null): string {
  if (p === null) return "null";
  return "point " + p.x;
}
console.log(onlyNull(null));
function whole(p: Point | null | undefined): string {
  const has = p !== undefined && p !== null && p.x !== undefined;
  return has ? "has" : "has not";
}
console.log(whole(null), whole(undefined));

// Values that come late, after the code they get to was looked at.
class Late {
  next: Late | null = null;
  constructor(readonly name: string) {}
}
function last(l: Late): Late {
  let at = l;
  while (at.next !== null) at = at.next;
  return at;
}
const first = new Late("a");
console.log(last(first).name);
first.next = new Late("b");
last(first).next = new Late("c");
console.log(last(first).name);

// Functions reached only from others, from a catch block, a finally block.
function deep(n: number): number {
  return n === 0 ? leaf() : deep(n - 1);
}
function leaf(): number {
  return 42;
}
function inCatch(): string {
  try {
    return nothing!.x.toFixed();
  } catch (e) {
    return onCatch(e);
  } finally {
    onFinally();
  }
}
function onCatch(e: unknown): string {
  return e instanceof TypeError ? "caught" : "other";
}
let finals = 0;
function onFinally(): void {
  finals++;
}
console.log(deep(3), inCatch(), finals);

// Arrays that are always arrays (or never).
interface Rows<T> {
  readonly length: number;
  at(i: number): T;
}
class Squares implements Rows<number> {
  get length(): number {
    return 4;
  }
  at(i: number): number {
    return i * i;
  }
}
function rows<T>(of: readonly T[] | Rows<T>): readonly T[] {
  if (Array.isArray(of)) return of;
  const out: T[] = [];
  for (let i = 0; i < of.length; i++) out.push(of.at(i));
  return out;
}
console.log(rows<string>(["a", "b"]).join(), rows<number>(new Squares()).join());
attempt("rows of null", () => rows<Point>(nothing as unknown as Point[]).length);

// Properties of `any`: fields of each representation, accessors.
class Mixed {
  n = 1.5;
  b = true;
  s = "s";
  m: number | undefined;
  o: Point | null = null;
  get twice(): number {
    return this.n * 2;
  }
  add(a: number, b?: number): number {
    return a + (b ?? 100);
  }
  tell(p: Point | null): string {
    return p === null ? "none" : "x" + p.x;
  }
  nothing(): void {}
}
const mixed: any = new Mixed();
console.log(mixed.n, mixed.b, mixed.s, mixed.m, mixed.o, mixed.twice, typeof mixed.n, typeof mixed.m);
console.log(mixed.add(1), mixed.add(1, 2), mixed.add(1, 2, 3), mixed.nothing());
console.log(mixed.tell({ x: 3 }), mixed.tell(null));
mixed.m = 7;
console.log(mixed.m, mixed.m + 1);

// Functions of `any`.
const two: any = (a: any, b: any) => String(a) + String(b);
console.log(two(1), two(1, "x"), two(1, "x", 3));
const notOne: any = undefined;
try {
  notOne();
} catch (e) {
  console.log(e instanceof TypeError);
}

// A function with properties.
interface Counter {
  (): number;
  step: (by: number) => void;
}
function counter(): Counter {
  let n = 0;
  const get = (): number => n;
  get.step = (by: number): void => {
    n += by;
  };
  return get;
}
const c = counter();
c.step(2);
const loose: any = c;
loose.step(3);
console.log(c(), loose());

// Read by name through an interface: the value is checked still.
interface Named {
  kind: "a" | "b";
  size: number;
  on?: boolean;
}
interface Wide {
  kind: string;
  size: number;
  on?: boolean;
}
function show(n: Named): string {
  return n.kind + n.size + n.on;
}
const wide: Wide = { kind: "a", size: 2 };
console.log(show(wide as Named));

// Type tests hidden in functions, on values of one kind.
function isText(v: unknown): v is string {
  return typeof v === "string";
}
function text(v: string | Point): string {
  if (isText(v)) return "text " + v;
  for (let i = 0; i < 2; i++) {
    if (i === 1) return "point " + v.x;
  }
  return "";
}
console.log(text({ x: 5 }), text({ x: 6, y: 1 }));

// The variable tested is assigned again.
function again(v: string | Point | null): string {
  let out = "";
  for (let i = 0; i < 3; i++) {
    if (v === null) {
      out += "-";
      v = { x: i };
    } else if (typeof v === "string") {
      out += v;
      v = null;
    } else {
      out += v.x;
      v = "s";
    }
  }
  return out;
}
console.log(again(null), again("t"), again({ x: 9 }));

// Never called, and called only by one never called.
function never(p: Point): number {
  return neverToo(p) + 1;
}
function neverToo(p: Point): number {
  return p.x + (p.y ?? 0);
}
const kept: { f: ((p: Point) => number) | null } = { f: null };
if (kept.f !== null) console.log(kept.f({ x: 1 }));
kept.f = never;
