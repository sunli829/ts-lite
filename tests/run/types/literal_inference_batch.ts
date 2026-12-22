// Generic literal inference: `T extends string` infers a union of literals.
type Size = "small" | "default" | "large";
function seg<T extends string>(props: {
  options: readonly { value: T; label: string }[];
  value: T;
  onChange: (value: T) => void;
}): T {
  props.onChange(props.value);
  return props.options[0].value;
}
let current: Size = "default";
function setSize(s: Size): void {
  current = s;
}
const first = seg({
  options: [{ value: "small", label: "S" }, { value: "large", label: "L" }],
  value: current,
  onChange: (value) => {
    setSize(value);
  },
});
console.log(first, current);

// `K[]` for `K extends keyof T` keeps the literal keys.
function pick<T extends object, K extends keyof T>(o: T, keys: K[]): K[] {
  return keys.filter((k) => k in o);
}
const keys = pick({ a: 1, b: "x", c: true }, ["a", "c"]);
const k0: "a" | "c" = keys[0];
console.log(keys, k0);

// `void` used as `unknown`: `undefined` once it ran.
const items: { onSelect: () => unknown }[] = [{ onSelect: () => setSize("small") }];
console.log(String(items[0].onSelect()), current);

// Tuple elements narrowed by constant index.
function range(r: [string | null, string | null] | null): string {
  return r && r[0] && r[1] ? `${r[0].toUpperCase()} – ${r[1].toUpperCase()}` : "none";
}
console.log(range(["a", "b"]), range(["a", null]), range(null));

// `reduce` with an integer seed for a `number[]`.
const widths = [3.5, 4];
console.log(widths.reduce((sum, w) => sum + w, 2 * (widths.length - 1)));

// `Exclude` on a union of literals; `toLocaleString`.
type Kind = "success" | "error" | "loading";
const marks: Record<Exclude<Kind, "loading">, string> = { success: "✓", error: "✗" };
console.log(marks.success, (1234567.891).toLocaleString("en-US"), (-9876.5).toLocaleString());
