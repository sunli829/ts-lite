// Generic arrow functions, generic function expressions, constructor overloads,
// and optional / rest / variadic tuple elements.

// 1. Top-level generic arrow functions & generic function expressions.
const id = <T>(x: T): T => x;
const pair = <A, B>(a: A, b: B): [A, B] => [a, b];
const withDefault = <T = string>(x: T): T[] => [x];
const lenOf = <T extends { length: number }>(x: T): number => x.length;
const firstOf = function <T>(xs: T[]): T | undefined {
  return xs.length > 0 ? xs[0] : undefined;
};
const asyncId = async <T>(x: T): Promise<T> => x;

console.log(id(42), id("ok"), pair("k", 7)[0], pair("k", 7)[1]);
console.log(withDefault("a")[0], withDefault<number>(9)[0]);
console.log(lenOf({ length: 5 }), lenOf({ length: 3, tag: "ok" }));
console.log(firstOf([10, 20]), firstOf<string>([]));

// Local generic arrow, local generic function, and generic arrow IIFE.
function testLocalGenerics(): void {
  const wrap = <T>(v: T): { v: T } => ({ v });
  function swap<A, B>(t: [A, B]): [B, A] {
    return [t[1], t[0]];
  }
  const s = swap(["x", 1]);
  const direct = (<T>(x: T): T => x)("iife");
  console.log(wrap(5).v, wrap("hi").v, s[0], s[1], direct);
}
testLocalGenerics();

// 2. Constructor overloads (plain, generic, rest params, and super()).
class Point {
  x: number = 0;
  y: number = 0;
  constructor();
  constructor(v: number);
  constructor(x: number, y: number);
  constructor(x?: number, y?: number) {
    if (x === undefined) {
      this.x = 0;
      this.y = 0;
    } else if (y === undefined) {
      this.x = x;
      this.y = x;
    } else {
      this.x = x;
      this.y = y;
    }
  }
}

class Point3D extends Point {
  z: number;
  constructor();
  constructor(x: number, y: number, z: number);
  constructor(x?: number, y?: number, z?: number) {
    super(x ?? 0, y ?? 0);
    this.z = z ?? 0;
  }
}

class Box<T> {
  items: T[] = [];
  constructor();
  constructor(first: T, ...rest: T[]);
  constructor(first?: T, ...rest: T[]) {
    if (first === undefined) {
      this.items = [];
    } else {
      this.items = [first, ...rest];
    }
  }
}

const p0 = new Point();
const p1 = new Point(5);
const p2 = new Point(3, 4);
const q0 = new Point3D();
const q1 = new Point3D(1, 2, 3);
const b0 = new Box<number>();
const b1 = new Box(10, 20, 30);
console.log(p0.x, p0.y, p1.x, p1.y, p2.x, p2.y);
console.log(q0.x, q0.y, q0.z, q1.x, q1.y, q1.z);
console.log(b0.items.length, b1.items.join(","));

// 3. Optional, named, variadic, and rest tuple elements.
type OptPair = [string, number?];
type NamedOpt = [label: string, count?: number];
type Pair = [string, number];
type Triple = [...Pair, boolean];
type Append<T, U> = [...T, U];
type TaggedNums = [string, ...number[]];

const o1: OptPair = ["only"];
const o2: OptPair = ["both", 99];
const n1: NamedOpt = ["named"];
const [ok1, ov1 = 7] = o1;
const [ok2, ov2 = 7] = o2;
const tr: Triple = ["t", 2, true];
const ap: Append<Pair, string> = ["a", 1, "end"];
const tn: TaggedNums = ["tag", 1, 2, 3];
console.log(o1[0], o1[1], o2[0], o2[1], n1[0], n1[1]);
console.log(ok1, ov1, ok2, ov2);
console.log(tr[0], tr[1], tr[2], ap[0], ap[1], ap[2]);
console.log(tn.length, tn[0], tn[3]);

async function main(): Promise<void> {
  const v = await asyncId("async-generic");
  console.log(v);
}
await main();
