// A string index signature with other members (in a declaration): the
// properties it does not declare are read by name, of its value type.
declare namespace Rich {
  interface Selection {
    type: string;
    anchor?: number;
    [key: string]: unknown;
  }
}
function describe(s: Rich.Selection): string {
  return `${s.type} ${s.anchor} ${s.empty} ${!s.empty} ${s.missing === undefined}`;
}
const s: Rich.Selection = { type: "text", anchor: 2, empty: true };
console.log(describe(s));
console.log(describe({ type: "node", empty: false }));
