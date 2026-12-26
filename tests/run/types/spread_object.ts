// Spreading values of types without known properties (`object`): their
// own properties copied by name at run time (design doc 11.17).
interface Style { alignSelf?: string; height?: number; width?: number }
function read<T>(v: T | (() => T)): T { return typeof v === "function" ? (v as () => T)() : v; }
function make(desktop: boolean, extra: object | (() => object) | undefined): Style {
  return {
    ...(desktop ? { alignSelf: "flex-start" } : {}),
    ...(read<object | undefined>(extra) ?? {}),
  };
}
const a = make(true, { height: 3, alignSelf: "center" });
console.log(a.alignSelf, a.height, a.width);
const b = make(false, () => ({ width: 5 }));
console.log(b.alignSelf, b.height, b.width);
const c = make(true, undefined);
console.log(c.alignSelf, c.height);
// Later properties win; getters of literals are read.
const src: object = { x: 1, get y() { return 2; } };
const o = { x: 0, ...src, z: 3 };
console.log(o.x, o.z);
const withY: { x: number; y?: number } = o;
console.log(withY.y);
const o2 = { ...src, x: 9 };
console.log(o2.x);
// A declared field written with another type throws.
const bad: object = { x: "no" };
try { const o3 = { x: 0, ...bad }; console.log(o3.x); } catch (e) { console.log(e instanceof TypeError); }
export {};
