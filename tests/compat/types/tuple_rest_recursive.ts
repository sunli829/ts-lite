// nsh-core/nshs#64: a tuple with a rest of itself.
type Tree = [string, ...Tree[]];
const tree: Tree = ["root", ["a", ["a1"], ["a2"]], ["b"]];
const names = ([name, ...children]: Tree): string =>
  children.length ? name + "(" + children.map(names).join() + ")" : name;
console.log(names(tree), tree[0].toUpperCase(), tree.length);
const depth = ([, ...rest]: Tree): number => 1 + Math.max(0, ...rest.map(depth));
console.log(depth(tree), depth(["x"]));
tree.push(["c", ["c1"]]);
console.log(names(tree), JSON.stringify(tree));
type Expr = [op: string, ...args: (number | Expr)[]];
function run([op, ...args]: Expr): number {
  const values = args.map((a) => (typeof a === "number" ? a : run(a)));
  return values.reduce((x, y) => (op === "+" ? x + y : x * y));
}
console.log(run(["+", 1, ["*", 2, 3], ["+", 4, 5]]));
export {};
