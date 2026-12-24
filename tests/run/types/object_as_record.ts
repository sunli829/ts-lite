// A value of an object type where a `Record<string, V>` is expected (directly,
// or as a property of an interface): a copy of its properties.
interface Classes {
  root?: string | null;
  nodes?: Record<string, string> | null;
}
const cls = { root: "r", nodes: { paragraph: "p", "heading[level=1]": "h1" } };
function show(c: Classes | undefined): void {
  console.log(c?.root, c?.nodes?.["heading[level=1]"], Object.keys(c?.nodes ?? {}).length);
}
show(cls);
const flat: Record<string, string> = cls.nodes;
console.log(flat.paragraph);
const extended = { ...cls, nodes: { ...cls.nodes, stock: "s" } };
show(extended);
const maybe: Record<string, number> | null = { a: 1, b: 2 } as { a: number; b: number };
console.log(Object.keys(maybe!).join(","), maybe!.b);
