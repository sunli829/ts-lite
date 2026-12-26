// String literal unions as strings; `||` of literal tests narrows; reads
// and writes with a union of literal keys; spread properties not in the
// expected type are left out; spread literals take the expected types.
type Side = "top" | "bottom" | "left";
function words(side: Side): string {
  return `${side[0].toUpperCase()}${side.slice(1)} ${side.length}`;
}
console.log(words("left"));
type Name = "plus" | "minus" | "chevron";
const GLYPH = { plus: "+", minus: "-" };
function glyph(n: Name): string {
  if (n === "plus" || n === "minus") return GLYPH[n];
  return "?";
}
console.log(glyph("plus"), glyph("chevron"));
type SoundName = "tap" | "open";
const loaded: { [K in SoundName]: number | undefined } = { tap: undefined, open: undefined };
for (const name of ["tap", "open"] as SoundName[]) loaded[name] = name.length;
console.log(loaded.tap, loaded.open);
function inner(p: { entry: number; detail?: string }) {
  return `${p.entry} ${p.detail}`;
}
function outer(props: { entry: number; icon?: string; detail?: string }) {
  return inner({ ...props });
}
console.log(outer({ entry: 1, icon: "i", detail: "d" }));
interface Style { outlineStyle?: "solid" | "dashed"; outlineWidth?: number; color?: string }
let term = false;
const mk = (): Style => ({ color: "c", ...(term ? {} : { outlineStyle: "solid", outlineWidth: 2 }) });
const a = mk();
term = true;
const b = mk();
console.log(a.outlineStyle, a.outlineWidth, a.color, b.outlineStyle, b.color);
let pointer = true;
const preset = () => {
  if (term) return { minHeight: 28, color: "t" };
  return pointer ? { minHeight: 28, paddingVertical: 4, color: "p" } : { minHeight: 34, borderWidth: 1, color: "q" };
};
term = false;
const p1 = preset();
console.log(p1.minHeight, p1.paddingVertical, p1.borderWidth, p1.color);
export {};
