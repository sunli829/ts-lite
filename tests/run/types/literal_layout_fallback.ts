interface Classes {
  root?: string | null;
  marks?: string | null;
}
function show(c: Classes): void { console.log(c.root, c.marks); }
const classes = { root: "r", extra: 1 };
show(classes);
