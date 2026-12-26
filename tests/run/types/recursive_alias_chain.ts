// A recursive alias holding `undefined` (`Nodes`): `Nodes | undefined` is a
// `Nodes`, and `nodes?.map(...)` maps to its element type.
type Nodes = { type: string; text?: string; content?: Nodes }[] | undefined;
const upper = (nodes: Nodes): Nodes =>
  nodes?.map((n) => ({ ...n, text: n.text?.toUpperCase(), content: upper(n.content) }));
console.log(JSON.stringify(upper([{ type: "p", text: "ab", content: [{ type: "t", text: "c" }] }])));
type X = { type: string; text?: string };
const b = (nodes: X[] | undefined): X[] | undefined => nodes?.map((n) => ({ type: n.type, text: "a" }));
console.log(JSON.stringify(b([{ type: "q" }])), b(undefined));
