// A declared union of literals and other types keeps its literals when
// read or spread (only fresh literals widen).
interface TextStyle {
  lineHeight?: number | "auto";
  color?: string;
  size?: "s" | "m";
}
const base = (): TextStyle => ({ color: "red", lineHeight: "auto" });
const below = () => ({ ...base(), paddingTop: 8 });
const style: TextStyle = { ...below(), color: "blue" };
const lh = style.lineHeight;
const again: TextStyle = { lineHeight: lh };
console.log(style.color, style.lineHeight, again.lineHeight);
let fresh = Math.random() > 2 ? 1 : "a";
fresh = "b";
console.log(fresh);
