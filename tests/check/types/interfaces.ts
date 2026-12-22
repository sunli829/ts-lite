interface Shape {
  area(): number;
}
class Bad implements Shape {
  size = 1;
}
interface P {
  x: number;
  y: number;
}
const a: P = { x: 1 };
const b: P = { x: 1, y: 2, z: 3 };
const c: P = { x: "1", y: 2 };
class K {
  constructor(public x: number) {}
}
const d: K = { x: 1 };
interface R {
  readonly id: number;
}
const r: R = { id: 1 };
r.id = 2;
const e: P = new K(1);
type Loop = Loop;
print("" + P);
const m: Shape = { area: 1 };
