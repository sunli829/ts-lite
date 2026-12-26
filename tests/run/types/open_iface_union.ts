// Interface values and unions used as interfaces whose optional properties
// they lack: read by name, checked by type when read.
interface Finish { backgroundColor?: string; boxShadow: string; borderColor?: string }
interface Style {
  backgroundColor?: string;
  boxShadow?: string | number[];
  opacity?: number;
  borderColor?: string;
  align?: "a" | "b";
  gap?: number | string;
}
const show = (s: Style) =>
  `${s.backgroundColor} ${s.boxShadow} ${s.opacity} ${s.borderColor} ${s.align} ${s.gap}`;
const f: Finish = { boxShadow: "s", borderColor: "b" };
console.log(show(f));
const pick = (b: boolean): Style | Finish => (b ? f : { opacity: 2 });
const s1: Style = pick(true);
const s2: Style | undefined = pick(false);
console.log(show(s1));
console.log(s2 === undefined ? "-" : show(s2));
console.log(show({ align: "a" as const, gap: 3 }));
console.log(show({ align: "b" as const, gap: "x", boxShadow: [1, 2] }));
type SP = Style | Style[] | false | null | undefined;
const view = (s: SP) => (s === false || s == null || Array.isArray(s) ? "-" : show(s));
let wide = true;
const get = (): SP => (wide ? { gap: 4, align: "a" as const } : f);
console.log(view(get()));
wide = false;
console.log(view(get()));
// A value of the wrong literal type, found when read.
const base = { opacity: 1 };
Object.defineProperty(base, "align", { value: "zzz" });
const st: Style = base;
try {
  console.log(st.opacity, st.align);
} catch (e) {
  console.log(e instanceof TypeError, (e as Error).message);
}

// A property of every member of a union of an interface and an object
// type, of different types: read by name.
interface Finish { backgroundColor?: string; boxShadow: string }
const plain: Finish = { boxShadow: "s" };
function fill(raised: boolean) {
  const v = raised ? plain : { backgroundColor: "red" };
  const spread = { ...(raised ? plain : { backgroundColor: "blue" }), opacity: 1 };
  return `${v.backgroundColor} ${spread.backgroundColor} ${spread.opacity}`;
}
console.log(fill(true), fill(false));
export {};
