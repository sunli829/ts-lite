// `const { [k]: v, ...rest } = dict`: the value and a copy without the key.
const contents: Record<string, string> = { a: "1", b: "2", c: "3" };
function drop(id: string): Record<string, string> {
  const { [id]: gone, ...rest } = contents;
  console.log(gone);
  return rest;
}
console.log(JSON.stringify(drop("b")), JSON.stringify(contents));
