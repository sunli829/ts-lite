// Rows of an `as const` table (a union of tuples of one length) destructured
// as the tuple of the unions of their elements.
type EasingName = "linear" | "easeOut" | "spring";
type Bezier = [number, number, number, number];
interface Phase { id: number; name: string; at: number; easing: EasingName; bezier: Bezier }
const preset = (name: EasingName): Bezier => [0, 0, 1, name === "linear" ? 1 : 0.5];
function sig<T>(v: T): T { return v; }
const phases = sig<Phase[]>(
  (
    [
      [1, "Ignition", 0, "linear"],
      [2, "Climb", 1.8, "easeOut"],
    ] as const
  ).map(([id, name, at, easing]) => ({ id, name, at, easing, bezier: preset(easing) })),
);
console.log(phases.map((p) => `${p.id}${p.name}${p.easing}${p.bezier[3]}`).join(","));
