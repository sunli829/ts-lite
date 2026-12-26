// `Array.from` / `of` / `isArray` and `Iterable<T>` in the prelude (design doc 11.14).
const a = Array.from([1, 2, 3], (x, i) => x * 10 + i);
const b = Array.from("abc");
const c = Array.from({ length: 3 }, (_, i) => i * i);
const m = new Map<string, number>([["k", 1]]);
const d = Array.from(m.keys());
const s = new Set([4, 5]);
const e = Array.from(s);
console.log(a.join(","), b.join("|"), c.join(","), d.join(","), e.join(","));
const o = Array.of(7, 8);
const o2 = Array.of<string>();
console.log(o.join(","), o2.length);
const v: number[] | string = Math.random() < 2 ? [1] : "s";
if (Array.isArray(v)) { console.log(v[0] + 1); } else { console.log(v.toUpperCase()); }
const u: unknown = [1, 2];
console.log(Array.isArray(u), Array.isArray(3), Array.isArray([1]));
function* gen(): Generator<number> { yield 1; yield 2; }
console.log(Array.from(gen()).join(","));
function total<I extends Iterable<number>>(xs: I): number { let t = 0; for (const x of xs) t += x; return t; }
console.log(total([1, 2, 3]), total(s), total(gen()));
