function f(s: string | null): i32 {
  return s.length;
}
const n: string = null;
let x: number | string = 1;
const y: number = x;
const z: i32 = 5;
const w = z === null;
function g(a: string | number): boolean {
  return a < 3;
}
const p: Node | null = null;
class Node {
  v: i32 = 0;
}
p.v = 1;
