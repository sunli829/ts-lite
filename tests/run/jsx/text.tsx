// Spaces between two children on one line are a text of their own; those
// around line breaks are not. Mapped expressions work in a `.tsx` file.
declare namespace JSX {
  type Element = string;
}
function Join(props: { children?: string[] }): JSX.Element {
  return "[" + (props.children ?? []).join("|") + "]";
}
const a = "a";
const b = "b";
console.log(<Join>{a} {b}</Join>);
console.log(<Join>{a}	{b}  c &lt;d&#62;</Join>);
console.log(
  <Join>
    {a}
    {b}
  </Join>,
);
console.log(<Join>{a} - {b}
  {a}</Join>);
const src = { p: 1, q: 2 };
const label = <Join>{a}{b}</Join>;
const twice = { [P in keyof src]: src[P] * 2 };
console.log(label, twice.p, twice.q);
