// Object type aliases that refer to themselves, and functions referring to
// themselves from nested callbacks.
type Tree = { v: number; kids: Tree[] };
const tree: Tree = { v: 1, kids: [{ v: 2, kids: [] }, { v: 3, kids: [{ v: 4, kids: [] }] }] };
const sum = (n: Tree): number => n.v + n.kids.reduce((s, k) => s + sum(k), 0);
console.log(sum(tree));
function depth(n: Tree): number {
  return 1 + Math.max(0, ...n.kids.map(depth));
}
console.log(depth(tree));

type Link = { value: string; next: Link | null };
const list: Link = { value: "a", next: { value: "b", next: null } };
function join(l: Link | null): string {
  return l === null ? "" : l.value + join(l.next);
}
console.log(join(list));

type Menu = { label: string; items?: Menu[] };
const menu: Menu = { label: "root", items: [{ label: "x" }, { label: "y", items: [{ label: "z" }] }] };
const labels = (m: Menu): string[] => [m.label, ...(m.items ?? []).flatMap(labels)];
console.log(labels(menu).join(","));

// An arrow with written types, calling itself from a callback.
const fact = (n: number): number => (n <= 1 ? 1 : [n].map((k) => k * fact(k - 1))[0]);
console.log(fact(5));
