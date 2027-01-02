// Properties read and written by a key of a union: of one type, of several,
// functions among them, and a key that is missing at run time.
type Same = { a: string | undefined; b: string | undefined; cc: string | undefined };
type Mixed = { a: number; b: string; c: boolean | null; d: number[] };
type Fns = { f: () => string; n: number; g: () => string };

const missing = (s: string | null | undefined) => s as keyof Same;

const same: Same = { a: "1", b: undefined, cc: "3" };
function read(k: keyof Same): string | undefined {
  return same[k];
}
function write(k: keyof Same, v: string): string {
  return (same[k] = v) + "!";
}
for (const k of ["a", "b", "cc", "a"] as const) console.log(k, read(k), write(k, k + k), read(k));
console.log(read(missing(undefined)), read(missing(null)));
console.log(write(missing(undefined), "u"), write(missing(null), "n"));
console.log(JSON.stringify(same), Object.keys(same).length);

const mixed: Mixed = { a: 1, b: "b", c: null, d: [1, 2] };
function pick(k: keyof Mixed): number | string | boolean | null | number[] {
  return mixed[k];
}
for (const k of ["a", "b", "c", "d"] as const) console.log(k, pick(k), typeof mixed[k]);

const fns: Fns = { f: () => "f", n: 2, g: () => "g" };
function fn(k: keyof Fns): string {
  const v = fns[k];
  return typeof v === "function" ? v() : String(v);
}
console.log(fn("f"), fn("n"), fn("g"));

// The object and the key once each, in order.
const log: string[] = [];
const at = <T>(name: string, v: T): T => (log.push(name), v);
at("o", same)[at<keyof Same>("k", "b")] = at("v", "w");
at("o2", same)[at<keyof Same>("k2", "cc")];
console.log(log.join(), same.b);

// Written in a loop long enough to be compiled while it runs.
const counts = { a: 0, b: 0, cc: 0 };
const names: (keyof typeof counts)[] = ["a", "b", "cc"];
for (let i = 0; i < 20000; i++) counts[names[i % 3]] += i % 7;
console.log(counts.a, counts.b, counts.cc);

// Literals of no, one and more units, one-byte and wider, on run-time strings.
const parts = ["", "a", "ab", "é", "ž", "žž", "a\0", "\0"];
function which(s: string): number {
  if (s === "") return 0;
  if (s === "a") return 1;
  if (s === "ab") return 2;
  if (s === "é") return 3;
  if (s === "ž") return 4;
  if (s === "žž") return 5;
  return s === "a\0" ? 6 : 7;
}
let sum = "";
for (let i = 0; i < 4000; i++) {
  const s = parts[i % 8];
  const t = ("-" + s + "-").slice(1, -1);
  if (i < 8 || i >= 3992) sum += which(t);
  else if (which(t) !== i % 8) sum += "?";
}
console.log(sum);

// The property a missing key names: a declared one, read before and after, and
// one with a setter.
{
  const o = { a: 1, b: 2, undefined: 3 };
  const f = (x: typeof o, k: "a" | "b"): string => {
    const before = x.undefined;
    x[k] = 9;
    return before + " " + x.undefined;
  };
  console.log(f(o, undefined as unknown as "a" | "b"), f(o, "a"), o.a, o.b);

  class C {
    a = 1;
    b = 2;
    set undefined(v: number) {
      console.log("set", v);
    }
  }
  const w = (x: { a: number; b: number }, k: "a" | "b"): void => {
    x[k] = 5;
  };
  const c = new C();
  w(c, undefined as unknown as "a" | "b");
  w(c, "b");
  console.log(c.a, c.b);
  const d = { a: 1, b: 2 };
  Object.defineProperty(d, "null", { set: (v: number) => console.log("set null", v) });
  w(d, null as unknown as "a" | "b");
  console.log(d.a, d.b);
}
