// `null` and `undefined` are distinct values and types (tsc --strict); the
// output is byte-for-byte that of tsc + node.

// Values, typeof, == and ===.
let n: string | null = null;
let u: string | undefined = undefined;
console.log(n, u, typeof n, typeof u, [n, null], [u, undefined], { n, u });
console.log(n == undefined, n === undefined, u == null, u === null, null == undefined);
console.log(String(n) + " " + String(u) + " " + n + u);
const nu: string | null | undefined = Math.random() > 2 ? "x" : undefined;
console.log(nu === undefined, nu === null, nu == null, nu ?? "dflt");

// Missing values are `undefined`.
interface Opt { v?: number; s?: string }
const o: Opt = {};
console.log(o.v, o.s, o.v === undefined, typeof o.s, o.s?.length);
function f(x?: string): string { return x === undefined ? "none" : x; }
console.log(f(), f("a"));
const m = new Map<string, number>([["a", 1]]);
console.log(m.get("a"), m.get("z"), m.get("z") === undefined);
const d: Record<string, number> = { k: 1 };
console.log(d["k"], d["q"], d["q"] ?? -1);
let later: number | undefined;
console.log(later);
function nothing(): void {}
console.log(nothing() === undefined, void 0);

// Array and string methods without a result.
const xs = [3, 1, 2];
console.log(xs.find(v => v > 5), xs.at(9), xs.at(-1), "ab".at(5), "ab".codePointAt(5), "ab".codePointAt(1));
const st: number[] = [1, 2];
console.log(st.pop(), st.pop(), st.pop(), st.shift());
const work = [1, 2, 3];
let sum = 0;
let cur: number | undefined;
while ((cur = work.pop()) !== undefined) sum += cur;
console.log(sum);
const q = [4, 5];
const first: number = q.pop()!;
console.log(first, q.length);
class Stack<T> {
  private items: T[] = [];
  push(x: T): void { this.items.push(x); }
  pop(): T | undefined { return this.items.pop(); }
}
const s = new Stack<string>();
s.push("a");
console.log(s.pop(), s.pop());

// Out-of-range reads where `undefined` is expected.
const a = [10, 20];
const w = ["x", "y"];
const t = "hi";
console.log(a[5] ?? 0, a[1] ?? 0, a[-1] === undefined, a[0] === undefined, a[0.5] == null);
console.log(typeof a[9], typeof a[0], t[5] ?? "-", t[1] ?? "-", t[2] === undefined);
console.log(w[3]?.length, w[0]?.length, w[4] || "none", w[1] || "none", a[7] || 9);
if (a[9]) console.log("bad"); else console.log("falsy");
if (!w[9]) console.log("missing");
const v: number | undefined = a[4];
console.log(v, f(w[8]), f(w[0]));
let i = 0;
while (a[i] !== undefined) i++;
console.log(i);

// A `?.` short-circuits the rest of its chain.
interface C { c: number; f(): number }
interface B { b: C; list: number[] }
interface O { a?: B; g?: () => string }
const o2: O = {};
const fb: B = { b: { c: 5, f: () => 7 }, list: [1, 2] };
const full: O = { a: fb, g: () => "g" };
console.log(o2.a?.b.c, full.a?.b.c, o2.a?.b.f(), full.a?.b.f(), o2.g?.(), full.g?.());
console.log(o2.a?.list[1], full.a?.list[1], o2.a?.list.length, full.a?.list[5] ?? "none");
const bs: (B | undefined)[] = [undefined, fb];
console.log(bs[0]?.b.c, bs[1]?.b.c, bs[3]?.b.c);
let calls = 0;
function side(): number { calls++; return 1; }
console.log(o2.a?.list[side()], calls);
