class P { constructor(public x: number) {} }
function keep<T extends object>(x: T): T { return x; }
console.log(keep(new P(1)).x, keep([1, 2]).length, keep({ a: 1 }).a);
let o: object = new P(2);
if (o instanceof P) console.log("P", o.x);
o = [3, 4];
console.log("arr", Array.isArray(o));
o = { k: 1 };
console.log(typeof o, o === o);
const f: object = (n: number): number => n;
console.log(typeof f);
function describe(v: object | null): string {
  if (v === null) return "null";
  return v instanceof P ? "P" : "other";
}
console.log(describe(null), describe(new P(0)), describe([1]));
type IsObj<T> = T extends object ? "yes" : "no";
const y: IsObj<P> = "yes";
const n: IsObj<string> = "no";
const m: IsObj<number[]> = "yes";
console.log(y, n, m);
const xs: object[] = [new P(5), [1]];
console.log(xs.length);
