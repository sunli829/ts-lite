// A module with self-referencing object aliases, used from other modules.
type DocNode = { type?: string; content?: DocNode[] | null };
type Tree = { kids?: Tree[] };
function size(n: DocNode): number {
  return 1 + (n.content ?? []).reduce((s, c) => s + size(c), 0);
}
export function demo(): number {
  return size({ type: "p", content: [{ type: "t" }, { content: [{}] }] });
}
export function kids(): number {
  const t: Tree = { kids: [{}, {}] };
  return t.kids?.length ?? 0;
}
