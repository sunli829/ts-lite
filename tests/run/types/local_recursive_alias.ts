interface J { type: string; text?: string; content?: J[] }
const doc: J = { type: "doc", content: [{ type: "p", text: "hi" }, { type: "p", content: [{ type: "t", text: "x" }] }] };
function f() {
  type DocNode = { type?: string; text?: string | null; content?: DocNode[] | null };
  const walk = (n: DocNode, d: number): void => { console.log(d, n.type, n.text ?? "-"); for (const c of n.content ?? []) walk(c, d + 1); };
  walk(doc as DocNode, 0);
}
f();
