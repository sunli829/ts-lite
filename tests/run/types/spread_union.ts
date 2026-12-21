// Spreads of nullable values, unions of object types and getter objects.
interface Style { width?: number; height?: number; color?: string }
function f(base: Style | undefined, tall: boolean): Style {
  const extra = tall ? { height: 10 } : { width: 5, color: "red" };
  return { color: "blue", ...extra, ...base };
}
const s = (x: Style) => `${x.width} ${x.height} ${x.color}`;
console.log(s(f({ width: 1 }, true)), "|", s(f(undefined, false)));
// A missing optional property keeps the earlier value.
interface S { d?: "a" | "b"; w?: number }
function g(x: S | undefined, t: S): S {
  return { w: 1, ...t, ...x };
}
const r = g({ d: "a" }, { d: "b", w: 2 });
console.log(r.d, r.w);
// Getters are read; methods are copied.
function mk(n: number) {
  return { a: 1, get b() { return n * 2; }, m() { return n + 1; } };
}
const o = { ...mk(3), c: 4 };
console.log(o.a, o.b, o.m(), o.c);
// A union with a getter object.
function look(n: number) {
  return { tag: "g", get cls() { return "c" + n; }, get style() { return { a: n }; } };
}
function pick(b: boolean) {
  return b ? { style: { b: 1, c: 2 } } : look(5);
}
const v = { ...pick(true), extra: 1 };
const w = { ...pick(false) };
console.log(JSON.stringify(v.style), v.extra, JSON.stringify(w.style), "tag" in w ? w.tag : "-", "cls" in w ? w.cls : "-");
// `??` keeps literal types.
type Side = "top" | "bottom";
const side = (x: Side | undefined): Side => x ?? "top";
console.log(side(undefined), side("bottom"));
export {};
