// `o?.p` tested true narrows `o`; `undefined` for a parameter with a
// default value; object literal branches and returns of different
// properties read as one object type.
interface O { sweep?: { n: number }; align?: "a" | "b"; width?: number }
function f(o?: O): string {
  const a = o?.sweep ? o.sweep.n : -1;
  const b = o?.align ? o.align : "-";
  return `${a} ${b}`;
}
console.log(f({ sweep: { n: 2 }, align: "b" }), f());
type Side = "top" | "bottom";
function pop(side: Side = "bottom"): string { return side; }
function g(s?: Side) { return pop(s); }
console.log(g(), g("top"));
function h(n: number = 5, m = 2): number { return n * m; }
const xs: (number | undefined)[] = [3, undefined];
for (const x of xs) console.log(h(x), h(1, xs[1] ?? undefined));
class K {
  base = 10;
  add(a: number, b: number = this.base): number { return a + b; }
}
const ov: { v?: number } = {};
console.log(new K().add(1, ov.v), new K().add(1, 2));
const opt: { style?: string; w?: number } = { style: "s" };
const c = opt.style ? { style: opt.style } : {};
console.log(c.style);
const d = { ...(opt.w ? { w: opt.w } : { flex: 1 }), z: 0 };
console.log(JSON.stringify(d));
let early = false;
function look(o?: { style?: string }) {
  if (early) return o?.style ? { style: o.style } : {};
  return { style: "x", track: 1 };
}
const l = look();
console.log(l.style, l.track);
early = true;
const l2 = look({ style: "y" });
console.log(l2.style, l2.track);
interface Style { height?: number; width?: number; color?: string }
type SP = Style | Style[] | false | null | undefined;
const show = (s: SP) =>
  s === false || s == null || Array.isArray(s) ? "-" : `${s.height} ${s.width} ${s.color}`;
let on = true;
const pick = () => (on ? { height: 1, width: 2 } : undefined);
console.log(show(pick()));
on = false;
console.log(show(pick()));

// Nested conditional expressions of such literals, spread.
function box(multi: boolean, pointer: boolean, edge: number) {
  const b = on
    ? multi ? { minHeight: 3, paddingTop: 1, paddingBottom: 1 } : { height: 3 }
    : multi
      ? pointer ? { minHeight: 30 - edge, paddingTop: 7, paddingBottom: 7 } : { minHeight: 30, paddingTop: 13, paddingBottom: 13 }
      : { height: 30 - edge };
  const s = { flex: 1, ...b };
  return `${s.flex} ${s.height} ${s.minHeight} ${s.paddingTop}`;
}
console.log(box(true, true, 2), box(false, true, 2), box(true, false, 0));

// An object literal satisfying a dictionary keeps its own properties.
interface Geometry { width: number; height: number }
const geometries = {
  pointer: { width: 28, height: 16 },
  small: { width: 34, height: 20 },
} satisfies Record<string, Geometry>;
const geometry = (size: "pointer" | "small"): Geometry => geometries[size];
console.log(geometry("small").width, geometries.pointer.height);
export {};
