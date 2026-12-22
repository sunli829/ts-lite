// Object literals with different properties in an array: one object type,
// the missing properties `undefined` (TypeScript's normalization).
const plans = [
  { id: "starter", price: "Free" },
  { id: "team", price: "$40", locked: true },
];
for (const p of plans) console.log(p.id, p.locked);
const tree = [{ name: "src/", folder: true }, { name: "a.ts" }];
console.log(tree.map((f) => f.folder ?? false));

// An arrow function called at once returns the expected type.
type Candle = { day: number; dir: "up" | "down" };
const candles: Candle[] = (() => {
  return Array.from({ length: 2 }, (_, day) => ({ day, dir: day > 0 ? "up" : "down" }));
})();
const one: Candle = (() => ({ day: 1, dir: "up" }))();
console.log(candles, one);

// A type parameter inferred from a callback's parameter in a union, or
// its default: the object argument checked with the parameter type.
interface BarProps<T = any> {
  value?: Extract<keyof T, string> | ((d: T, i: number) => number) | null;
  base?: number | Extract<keyof T, string> | ((d: T, i: number) => number);
  label?: Extract<keyof T, string> | ((d: T, i: number) => string) | null;
  stagger?: number;
}
function bar<T = any>(props: BarProps<T>): string {
  const label = typeof props.label === "function" ? "fn" : String(props.label);
  return `${String(props.value)} ${String(props.base)} ${label} ${props.stagger ?? 0}`;
}
type Step = { name: string; end: number; start: number };
console.log(bar({ value: "end", base: "start", label: (d: Step) => d.name }));
console.log(bar({ value: "high", base: "low", stagger: 0.5 }));
interface PieProps<T = any> {
  sliceClass?: string | ((d: T, index: number) => string) | null;
}
function pie<T = any>(props: PieProps<T>): string {
  const f = props.sliceClass;
  return typeof f === "function" ? f(undefined as T, 3) : String(f);
}
const FILLS = ["a", "b"];
console.log(pie({ sliceClass: (_, i) => FILLS[i % FILLS.length] }));
