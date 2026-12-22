// Interfaces, object types, object literals and type aliases.
interface Shape {
  name: string;
  area(): number;
}
interface Named {
  readonly name: string;
}
interface Point {
  x: number;
  y: number;
}
interface Point3 extends Point {
  z: number;
}

class Sq implements Shape {
  constructor(public name: string, public side: number) {}
  area(): number {
    return this.side * this.side;
  }
}
class Circle implements Shape {
  name = "circle";
  constructor(public r: number) {}
  area(): number {
    return 3 * this.r * this.r;
  }
}

function describe(s: Shape): string {
  return s.name + ": " + s.area();
}
const shapes: Shape[] = [new Sq("sq", 2), new Circle(1)];
for (const s of shapes) {
  print(describe(s));
}
const n: Named = shapes[0];
print("named " + n.name);

const p: Point = { x: 1, y: 2 };
const q = { y: 5, x: 3 };
function len2(v: Point): number {
  return v.x * v.x + v.y * v.y;
}
print(`len2 ${len2(p)} ${len2(q)}`);
p.x = 10;
print("p.x " + p.x);
const p3: Point3 = { x: 1, y: 2, z: 3 };
print("p3 as a point " + len2(p3) + ", z " + p3.z);

// Properties are evaluated in source order.
let order = "";
function tag(s: string, v: number): number {
  order += s;
  return v;
}
const o = { b: tag("b", 1), a: tag("a", 2) };
print(`order ${order} a=${o.a} b=${o.b}`);

// A class instance matches an object type structurally.
class Vec2 {
  constructor(public x: number, public y: number) {}
}
print("vec2 " + len2(new Vec2(3, 4)));

type Pair = { first: string; second: number };
const pairs: Pair[] = [
  { first: "a", second: 1 },
  { first: "b", second: 2 },
];
let total: number = 0;
for (const pr of pairs) {
  total += pr.second;
}
print("pairs " + total + " " + pairs[1].first);

type Line = { from: Point; to: Point };
const line: Line = { from: { x: 0, y: 0 }, to: { x: 3, y: 4 } };
line.to.y = 0;
print("line " + len2(line.to));

const p2 = p;
print(`eq ${p2 == p} ${p == { x: 10, y: 2 }}`);
print(`instanceof ${shapes[0] instanceof Sq} ${shapes[1] instanceof Sq}`);

let acc = 0;
for (let i = 0; i < 2000; i++) {
  const t = { x: i, y: 1 };
  acc += len2(t) > 0 ? 1 : 0;
}
print("acc " + acc);
