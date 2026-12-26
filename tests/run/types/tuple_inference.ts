// Tuples inferred for type parameters constrained by tuple types and for
// generic rest parameters; homomorphic mapped types keep tuples; tuples
// indexed by a variable.
function tup<T extends readonly unknown[] | []>(x: T): T {
  return x;
}
const a = tup([1, "a", true]);
const n: number = a[0];
const s: string = a[1];
const e = tup([]);
const xs: number[] = [1, 2];
const f = tup(xs);
const g = tup([[1, 2], "s"]);
const g0: number[] = g[0];
console.log(n, s, a[2], a.length, e.length, f.length, g0);

function pack<T extends unknown[]>(...args: T): T {
  return args;
}
const p0 = pack();
const p1 = pack(1, [2], { k: "v" });
const k: string = p1[2].k;
function count<T extends unknown[]>(...args: T): number {
  return args.length;
}
console.log(p0.length, p1[0], p1[1], k, count(1, "two", 3));

type Boxed<T> = { [K in keyof T]: { v: T[K] } };
const b: Boxed<[number, string]> = [{ v: 1 }, { v: "x" }];
const bv: string = b[1].v;
type Same<T> = { [K in keyof T]: T[K] };
const m: Same<[number, string]> = [1, "z"];
console.log(b[0].v, bv, m[1]);

const t: [number, string, boolean] = [1, "a", true];
for (let i = 0; i < t.length; i++) {
  const el: number | string | boolean = t[i];
  console.log(i, el);
}
let j = 3;
try {
  console.log(t[j]);
} catch (err) {
  console.log("out of bounds:", (err as Error).name);
}
