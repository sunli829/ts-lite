// An empty array in one branch of a conditional takes the other branch's
// array type.
const xs = [1, 2];
const c = xs.length > 1;
const a = c ? xs.map((x) => x * 2) : [];
const b = c ? [] : xs;
const d: string[] = c ? ["q"] : [];
function f(): number[] {
  return c ? [] : xs;
}
console.log(a, b, d, f());

// Parameters are contravariant: a function taking an object type may be
// used as one taking a type with more properties (also when it may be
// `undefined`).
interface ScrollEvent {
  offset: { x: number; y: number };
  size: number;
}
class Holder {
  onScroll = (e: { offset: { y: number } }) => console.log("y", e.offset.y);
}
const h: Holder | null = xs.length < 5 ? new Holder() : null;
const g: ((e: ScrollEvent) => void) | undefined = h?.onScroll;
g?.({ offset: { x: 5, y: 6 }, size: 1 });
const k: (e: ScrollEvent) => void = (e: { size: number }) => console.log("size", e.size);
k({ offset: { x: 1, y: 2 }, size: 3 });
