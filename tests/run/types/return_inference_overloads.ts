// Return type inference with several return types.
function pick(b: boolean) {
  if (b) return 1;
  return "one";
}
console.log(pick(true), pick(false));
function maybe(n: number) {
  if (n > 0) return n * 2;
  return undefined;
}
console.log(maybe(2), maybe(-1));
const arrow = (s: string) => (s.length > 2 ? s : null);
console.log(arrow("abc"), arrow("a"));

// Known return types including undefined allow a bare return.
function find(xs: number[], x: number): number | undefined {
  for (let i = 0; i < xs.length; i++) if (xs[i] === x) return i;
  return;
}
console.log(find([4, 5, 6], 5), find([4], 9));

// Function overloads.
function conv(x: number): string;
function conv(x: string): number;
function conv(x: number | string): number | string {
  if (typeof x === "number") return String(x);
  return x.length;
}
const s1: string = conv(42);
const n1: number = conv("hello");
console.log(s1, n1);
function make(kind: "num"): number;
function make(kind: "str"): string;
function make(kind: string): number | string {
  return kind === "num" ? 1 : "s";
}
console.log(make("num") + 1, make("str") + "!");

// Exhaustive switch on a discriminated union.
type Shape = { kind: "circle"; r: number } | { kind: "rect"; w: number; h: number };
function area(s: Shape): number {
  switch (s.kind) {
    case "circle":
      return 3 * s.r * s.r;
    case "rect":
      return s.w * s.h;
  }
}
console.log(area({ kind: "circle", r: 2 }), area({ kind: "rect", w: 2, h: 3 }));

// An interface with only an index signature is a dictionary.
interface Scores {
  [name: string]: number;
}
const sc: Scores = { a: 1 };
sc["b"] = 2;
const b = sc["b"];
console.log(b === undefined ? -1 : b + 1, sc["zz"]);

// A conversion stored into a union keeps its own result type.
function label(x: number): boolean | string {
  return String(x);
}
const lab: number | string = String(7);
console.log(label(3), lab);
