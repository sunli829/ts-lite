// An `object` used as an object type whose properties are all optional:
// read by name (TypeScript allows it).
interface IS { color?: string; fontSize?: number }
type Opts = { style?: IS | (() => IS) };
function look(o: Opts): string {
  const s = typeof o.style === "function" ? o.style() : o.style;
  return `${s?.color}/${s?.fontSize}`;
}
type Style = () => object;
const f = (style?: Style) => look({ style });
console.log(f(() => ({ color: "red" })), f());
const o: object = { color: "green", fontSize: 3 };
const a: IS = o;
const h: () => object = () => ({ color: "blue" });
const g: () => IS = h;
console.log(a.color, a.fontSize, g().color);
