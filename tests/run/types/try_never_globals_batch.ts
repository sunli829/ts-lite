// Definite assignment through try / catch / finally.
function f(fail: boolean): string {
  let r: string;
  try {
    if (fail) throw new Error("x");
    r = "ok";
  } catch (e) {
    if (!(e instanceof Error)) throw e;
    r = "caught " + e.message;
  }
  return r;
}
function g(): string {
  let a: string;
  let b: string;
  try {
    a = "1";
    b = "2";
  } finally {
    console.log("cleanup");
  }
  return a + b;
}
console.log(f(false), f(true), g());

// Throwing a value narrowed to `never`.
type Shape = { kind: "sq"; s: number } | { kind: "ci"; r: number };
function area(x: Shape): number {
  switch (x.kind) {
    case "sq":
      return x.s * x.s;
    case "ci":
      return 3 * x.r * x.r;
    default:
      throw x;
  }
}
function area2(x: Shape): number {
  if (x.kind === "sq") return 1;
  else if (x.kind === "ci") return 2;
  else throw x;
}
function pick(k: "a" | "b"): number {
  switch (k) {
    case "a":
      return 1;
    case "b":
      return 2;
    default:
      throw k;
  }
}
console.log(area({ kind: "sq", s: 2 }), area({ kind: "ci", r: 1 }), area2({ kind: "ci", r: 1 }), pick("b"));

// Conversions of literal-typed values.
let per: "10" | "25" = "10";
const n = Number(per);
const s: "a" | "b" = "a";
console.log(n * 2, String(s), Boolean(s));

// `keyof typeof` a global object built from other globals.
const mk = (s: string) => `<${s}>`;
const landscape = mk("l");
const portrait = mk("p");
const sources = { landscape, portrait, missing: "asset:/missing.png" } as const;
type Source = keyof typeof sources;
let source: Source = "portrait";
console.log(sources[source], sources.missing);

// An object argument with an IIFE property: the type argument comes from
// the other properties, the IIFE gets the parameter type.
const several = () => Math.random() > 2;
interface Col<T> {
  key: Extract<keyof T, string>;
  title: string;
}
interface Props<T = any> {
  data: T[];
  columns: Col<T>[];
  rowClasses?: string[];
}
function table<T = any>(p: Props<T>): string {
  return `${p.data.length} ${p.columns.map((c) => c.key).join()} ${p.rowClasses?.join() ?? ""}`;
}
function first<T>(p: Props<T>): T {
  return p.data[0];
}
type Person = { name: string; age: number };
const people: Person[] = [{ name: "a", age: 1 }];
console.log(
  table({
    data: people,
    columns: [{ key: "name", title: "N" }, { key: "age", title: "A" }],
    rowClasses: (() => {
      if (several()) return [];
      return ["x", "y"];
    })(),
  }),
);
console.log(
  first({
    data: people,
    columns: [],
    rowClasses: (() => {
      if (several()) return [];
      return ["x"];
    })(),
  }).name,
);
