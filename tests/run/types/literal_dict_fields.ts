interface Classes {
  root?: string | null;
  nodes?: Record<string, string> | null;
  marks?: Record<string, string> | null;
}
interface Props { classes?: Classes; n: number }
function show(p: Props): void {
  const c = p.classes;
  console.log(c?.root, c?.nodes ? Object.keys(c.nodes).join(",") : "-", c?.marks?.["bold"]);
}
const base = {
  content: "x",
  nodes: { paragraph: "p", heading: "h" },
  marks: { bold: "b", italic: "i" },
};
show({ classes: base, n: 1 });
const classes = { ...base, nodes: { ...base.nodes, stock: "s" } };
show({ classes, n: 2 });
