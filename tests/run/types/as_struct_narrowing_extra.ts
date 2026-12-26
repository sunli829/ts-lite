type J = { type?: string | null; text?: string | null; content?: J[] | null; marks?: { type?: string | null }[] | null };
function nodeAt(i: number): J | null { return i < 0 ? null : { type: "p", content: [{ text: "ab", marks: [{ type: "bold" }] }] }; }
type DocNode = { type?: string; text?: string | null; content?: DocNode[] | null };
function nodeSize(node: DocNode): number {
  if (node.text != null) return node.text.length;
  return 2 + (node.content ?? []).reduce((sum, child) => sum + nodeSize(child), 0);
}
const node = nodeAt(0) as DocNode | null;
console.log(node ? nodeSize(node) : -1);
function walk(node: DocNode & { marks?: { type?: string }[] | null }, pos: number): number {
  let n = node.marks?.length ?? 0;
  for (const child of node.content ?? []) n += walk(child, pos + 1);
  return n;
}
if (node) console.log(walk(node, 0));
