// An object whose array property is of the recursive union's member types
// for the union (`{ label; submenu: Item[] }` for `Item | null`).
type Item = { type: "separator" } | { label?: string; submenu?: readonly (Item | null)[] };
const sub: Item[] = [{ type: "separator" }];
const one = { label: "x", submenu: sub };
const a: Item | null = one;
const two = { label: "y" };
const b: Item | null = two;
console.log(JSON.stringify([a, b]));
