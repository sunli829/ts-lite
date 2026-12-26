// Object literal constants used as interfaces whose optional properties
// they lack or have in another representation.
interface Style { opacity?: number; margin?: number; color?: string }
type StyleProp = Style | false | null | undefined | StyleProp[];
function show(s: StyleProp): string {
  if (!s) return "none";
  if (Array.isArray(s)) return s.map(show).join(",");
  return `${s.opacity} ${s.margin} ${s.color}`;
}
const pressed = { opacity: 0.7 };
const dimmed = { opacity: 0.5, color: "red" };
console.log(show(pressed), "|", show(dimmed));
console.log(show([pressed, { margin: 2 }, false]));
const s: Style = pressed;
s.margin = 4;
console.log(show(s), JSON.stringify(pressed));
s.opacity = undefined;
console.log(show(s), JSON.stringify(pressed));

interface Look { selected?: () => boolean; size?: "small" | "big"; opacity?: number }
function look(o?: Look): string { return `${o?.selected?.()} ${o?.size} ${o?.opacity}`; }
const sel = { selected: () => true, size: "small" as const };
const faded = { opacity: 1 };
console.log(look(sel), "|", look(faded), "|", look());
const l: Look = faded;
l.opacity = undefined;
console.log(look(l));
l.opacity = 3;
console.log(look(l), faded.opacity);

const o = { x: 1, y: "a", b: true };
(o as { x?: number; b?: boolean }).x = undefined;
(o as { x?: number; b?: boolean }).b = undefined;
console.log(JSON.stringify(o));
