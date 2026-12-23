// `typeof x.a` and `typeof x.a.b` of a local's properties.
type Slice = { content: { text: string }[]; meta: { size: number } };
function f(slice: Slice) {
  const c = slice.content as typeof slice.content;
  const m: typeof slice.meta = slice.meta;
  const n: typeof slice.meta.size = m.size + 1;
  return `${c.length} ${n}`;
}
console.log(f({ content: [{ text: "a" }], meta: { size: 2 } }));
