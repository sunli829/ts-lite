// The name of the object holding the callback used to expand every path
// through the shared types in its parameter (#4).
type T0 = { a: number };
type T1 = { a: T0; b: T0; c: T0; d: T0 };
type T2 = { a: T1; b: T1; c: T1; d: T1 };
type T3 = { a: T2; b: T2; c: T2; d: T2 };
type T4 = { a: T3; b: T3; c: T3; d: T3 };
type T5 = { a: T4; b: T4; c: T4; d: T4 };
type T6 = { a: T5; b: T5; c: T5; d: T5 };
type T7 = { a: T6; b: T6; c: T6; d: T6 };
type T8 = { a: T7; b: T7; c: T7; d: T7 };
type T9 = { a: T8; b: T8; c: T8; d: T8 };

const table: {
  p: { size?: (m: T9) => number };
  q: { size?: (m: number) => number };
} = { p: {}, q: { size: (m) => m } };

function has(kind: "p" | "q"): boolean {
  const spec = table[kind];
  return spec.size !== undefined;
}
console.log(has("p"), has("q"));
