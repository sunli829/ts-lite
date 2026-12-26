// `const item = node && ...`: testing `item` narrows `node` (TypeScript's
// aliased conditions).
function al(get: () => { type: string } | null) {
  const node = get();
  const item = node && node.type.length > 0;
  const added = item ? { type: node.type } : { type: "p" };
  return added.type;
}
console.log(al(() => ({ type: "li" })), al(() => null));
function al2(x: string | number) {
  const isStr = typeof x === "string";
  return isStr ? x.toUpperCase() : x + 1;
}
console.log(al2("a"), al2(1));
