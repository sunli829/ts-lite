// Getter-only and readonly properties as properties of object types (as
// TypeScript allows); writes through them throw, as in JavaScript.
class C {
  get x(): number { return 5; }
  y = 1;
}
const a: { x: number; y: number } = new C();
console.log(a.x, a.y);
const o = { y: 2, get x(): number { return 7; } };
const b: { x: number; y: number } = o;
console.log(b.x, b.y);
try {
  a.x = 3;
} catch (e) {
  console.log(e instanceof TypeError, (e as Error).message);
}
class R { readonly z = 1; }
const r: { z: number } = new R();
r.z = 2;
console.log(r.z);
// Optional properties the literal omits, function-typed ones included.
interface P { a?: number; b?: number; cb?: (x: number) => void; get g(): string }
const q: P = { a: 2, get g() { return "g" + o.x; } };
console.log(q.a, q.b, q.cb === undefined, q.g);
// Inference through a generic alias.
type Live<T> = T | (() => T);
const read = <T,>(v: Live<T> | undefined): T | undefined =>
  typeof v === "function" ? (v as () => T)() : v;
const n: number | undefined = read(3);
const t: string | undefined = read(() => "x");
console.log(n, t);
export {};
