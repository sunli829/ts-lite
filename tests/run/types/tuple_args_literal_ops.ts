// A tuple for an array parameter `readonly T[]`: `T` is the union of its
// elements; a union of such tuples is read as an array of their elements.
function each<T>(of: readonly T[] | null | undefined, f: (x: T) => string): string[] {
  return (of ?? []).map(f);
}
const rows = [
  ["cover", "contain"],
  ["fill", "none"],
] as const;
console.log(each(rows, (r) => r.join("/")));
const modes = ["contain", "cover"] as const;
console.log(each(modes, (m) => m.toUpperCase()));
const tints = [
  { label: "A", tone: "accent" },
  { label: "I", tone: "info" },
] as const;
// Values of literal types concatenate as strings.
console.log(each(tints, (t) => t.label + t.tone));
type Tone = "up" | "down";
const tone: Tone = rows.length > 1 ? "up" : "down";
const side: "left" | "right" = "left";
console.log(tone + "-" + side, side + tone);
