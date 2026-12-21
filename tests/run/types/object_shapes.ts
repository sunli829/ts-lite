// Computed keys of literal union types, normalized object literals used
// as unions of object types.
interface Frames { opacity?: number[]; translateX?: number[]; translateY?: number[] }
type Keyframes = Frames | Frames[];
function pop(side: "top" | "left", d: number): Keyframes {
  const axis = side === "top" ? "translateY" : "translateX";
  return { opacity: [0, 1], [axis]: [d, 0] };
}
const one = (k: Keyframes): Frames => (Array.isArray(k) ? {} : k);
const a = one(pop("top", 4));
const b = one(pop("left", 2));
console.log(a.opacity, a.translateY, a.translateX, b.translateX, b.translateY);

class Node { v = 1 }
type Step = { scale: number } | { translateX: number | Node } | { translateY: number | Node };

function steps(top: boolean, d: number): Step[] {
  const slide = top ? { translateY: d } : { translateX: d };
  return [{ scale: 0.96 }, slide];
}
const show = (s: Step) =>
  "translateX" in s ? `x${s.translateX}` : "translateY" in s ? `y${s.translateY}` : `s${s.scale}`;
console.log(steps(true, 4).map(show).join(" "), steps(false, -4).map(show).join(" "));
export {};
