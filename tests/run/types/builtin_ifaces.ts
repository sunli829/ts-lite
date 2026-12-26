// Strings and arrays are interface values: they implement interfaces with
// the methods of their prototypes (dynamic dispatch through an itable).
function sum(xs: Iterable<number>): number {
  let s = 0;
  for (const x of xs) s += x;
  return s;
}
function chars(s: Iterable<string>): string[] {
  const out: string[] = [];
  for (const c of s) out.push(c);
  return out;
}
// Mixed implementations in one array.
const many: Iterable<number>[] = [[1, 2], new Set([3]), new Float64Array([4.5])];
let t = 0;
for (const it of many) t += sum(it);
console.log(t);
// Strings and string arrays.
console.log(chars("héllo").join("|"), chars(["a", "b"]).join("|"));
// A field, a function type, a return value.
class Source {
  constructor(public items: Iterable<number>) {}
}
const src = new Source([5, 6, 7]);
console.log(sum(src.items));
const f: (xs: Iterable<number>) => number = sum;
console.log(f([1, 1, 1]));
function pick(useSet: boolean): Iterable<number> {
  return useSet ? new Set([10, 20]) : [1, 2];
}
console.log(sum(pick(true)), sum(pick(false)));
// Virtual methods.
class Acc {
  total = 0;
  addAll(xs: Iterable<number>): void {
    for (const x of xs) this.total += x;
  }
}
class DoubleAcc extends Acc {
  addAll(xs: Iterable<number>): void {
    for (const x of xs) this.total += 2 * x;
  }
}
const accs: Acc[] = [new Acc(), new DoubleAcc()];
for (const a of accs) a.addAll([1, 2, 3]);
console.log(accs.map((a) => a.total).join(","));
// Readonly arrays and object arrays.
const ro: readonly number[] = [9, 9];
console.log(sum(ro));
class P {
  constructor(public n: number) {}
}
function names(ps: Iterable<P>): number {
  let s = 0;
  for (const p of ps) s += p.n;
  return s;
}
console.log(names([new P(1), new P(2)]), names(new Set([new P(3)])));
// Manual iteration through the protocol.
const it: Iterable<number> = [7, 8];
const g = it[Symbol.iterator]();
console.log(g.next().value, g.next().value, g.next().done);
// `typeof` and `===` of interface values that are strings.
function show(x: Iterable<string>): string {
  if (typeof x === "string") return "str:" + x.length;
  return "other:" + typeof x;
}
console.log(show("abc"), show(["a"]), show(new Set(["z"])));
let k = 1;
const a: Iterable<string> = "a" + k;
const b: Iterable<string> = "a1";
const arr = [1];
const c: Iterable<number> = arr;
const d: Iterable<number> = arr;
console.log(a === b, a !== b, c === d);
// Other interfaces built-in values implement with their methods.
interface Joinable {
  join(separator: string): string;
}
const js: Joinable[] = [[1, 2], [3]];
console.log(js.map((j) => j.join("-")).join(" "));
