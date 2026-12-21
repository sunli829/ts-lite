// An object used as an object type with optional properties it lacks:
// those are read by name at run time (TSL-P2005, design doc 11.17).
const a = { x: 1 };
const b: { x: number; y?: number } = a;
console.log(b.x, b.y);
function f(o?: { x?: number; y?: number }) {
  console.log(o?.x, o?.y);
}
f(a);

// Nested: objects whose properties hold such objects.
interface Finish {
  backgroundColor?: string;
  boxShadow: string;
}
const fd = { card: { boxShadow: "a" }, inset: { boxShadow: "b", backgroundColor: "x" } };
const r: Record<"card" | "inset", Finish> = fd;
console.log(r.card.boxShadow, r.card.backgroundColor, r.inset.backgroundColor);

// `Record<K, V>` parameters infer `K` from an object's keys.
function tokens<K extends string>(names: Record<K, string>): Record<K, string> {
  return names;
}
const t = tokens({ s1: "a", s2: "b" });
console.log(t.s1, t.s2);

// A literal for a type parameter constrained to literals keeps its type.
interface Table {
  radius: number;
  ring: string;
}
function key<K extends keyof Table>(name: K): K {
  return name;
}
const k: "ring" = key("ring");
console.log(k);

// Functions taking a type where one taking `any` is expected.
const g: (v: any) => void = (n: number) => console.log(n * 2);
g(4);
try {
  g("x");
} catch (e) {
  console.log(e instanceof TypeError);
}
