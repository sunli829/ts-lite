// Properties that hold a value or a function returning one (`boolean | (()
// => boolean)`), read by name from objects of other types.
type Live<T> = T | (() => T);
interface Look {
  size?: "small" | "large";
  selected?: Live<boolean | undefined>;
  label?: Live<string | undefined>;
}
function read<T>(v: Live<T>): T {
  return typeof v === "function" ? (v as () => T)() : (v as T);
}
function show(o?: Look): string {
  return `${o?.size} ${read(o?.selected)} ${read(o?.label)}`;
}
let on = true;
function make() {
  return { selected: () => on, extra: 1 };
}
function value(b: boolean) {
  return { selected: b, label: "l", extra: "e" };
}
const made = make();
console.log(show(made));
on = false;
console.log(show(made));
console.log(show(value(true)));
const look = { size: "small", selected: () => on } as const;
console.log(show(look));
const both = { label: () => "x", selected: undefined };
console.log(show(both));
console.log(show());
