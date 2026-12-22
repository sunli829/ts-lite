// Non-mutating methods on a tuple read it as an array of the union of its
// elements, literal types kept.
type Mode = "system" | "light" | "dark";
function take(v: Mode): string {
  return v.toUpperCase();
}
const modes = (["system", "light", "dark"] as const).map((value) => ({
  label: value,
  pick: () => take(value),
}));
console.log(modes.map((m) => m.pick()).join());
const t = ["light", "dark"] as const;
const all: Mode[] = t.filter((m) => m !== "light");
console.log(all, t.includes("dark"));
const mixed: [number, string] = [1, "a"];
console.log(mixed.map((x) => typeof x).join());
// Arguments are checked against the receiver's element type.
const u: readonly Mode[] = ["light"];
const v: Mode[] = ["light"];
console.log(u.includes("dark"), v.includes("light"), v.indexOf("light"));
