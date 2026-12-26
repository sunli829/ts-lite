// A tuple whose elements share one representation (all references, or all
// of one numeric type) is an array: used as an array of its element type it
// is the same array (changes are seen through both, as in JavaScript).
class A {
  constructor(public n: number) {}
}
function sum(xs: number[]): number {
  let s = 0;
  for (const x of xs) s += x;
  return s;
}
const p: [number, number] = [1, 2];
const xs: number[] = p;
xs[0] = 10;
console.log(p[0], p[1], sum(p), p.length, Array.isArray(p));
const q: [A, A] = [new A(1), new A(2)];
const as: A[] = q;
as[1] = new A(5);
console.log(q[1].n, JSON.stringify(p), q.map((a) => a.n));
const [u, v] = q;
console.log(u.n, v.n);
q[0] = new A(7);
console.log(as[0].n);
// Read only: any element types of the same representation.
class B extends A {}
const mixed: [A, B, string] = [new A(1), new B(2), "s"];
const r: readonly (A | string)[] = mixed;
console.log(r.length, r[2]);
// A tuple of elements of different representations is a struct.
const m: [number, string] = [1, "x"];
console.log(m, JSON.stringify(m), [...m]);
const s: [string, string] = ["a", "b"];
const ss: string[] = s;
console.log(ss.join("-"), s);
const back = JSON.parse<[number, number]>("[3,4]");
console.log(back[1], back);
for (const x of p) console.log(x);
let i = 1;
console.log(p[i]);
// Fixed-length arrays that do not escape are replaced by their elements.
function dist(n: number): number {
  let total = 0;
  for (let k = 0; k < n; k++) {
    const pt: [number, number] = [k, k + 1];
    pt[1] = pt[1] * 2;
    total += pt[0] + pt[1] + pt.length;
  }
  return total;
}
console.log(dist(4));
