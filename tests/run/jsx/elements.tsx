// JSX elements are calls of the component with its props (tsc's rules for
// function components): attributes, `true` for a bare attribute, spreads,
// one child as `children` and several as an array, text trimmed as in tsc,
// fragments as the array of their children; the value is a JSX.Element.
declare namespace JSX {
  type Leaf = string | number | boolean | null | undefined;
  type Element = Leaf | Leaf[];
}
function Box(props: { title: string; children?: JSX.Leaf[] }): JSX.Element {
  return `[${props.title}: ${(props.children ?? []).join("|")}]`;
}
function Row(props: { n: number; flag?: boolean }): JSX.Element {
  return props.flag ? props.n * 2 : props.n;
}
function Text(props: { children: string }): JSX.Element {
  return props.children.toUpperCase();
}
const extra = { n: 5 };
const ns = { Row };
console.log(<Row n={1} />, <Row n={1} flag />, <Row {...extra} />, <ns.Row n={7} />);
console.log(<Text>
    hello    world
    again &amp; again
  </Text>);
console.log(<Box title="t">a{1}{true}</Box>);
const frag: JSX.Element = <>{1}{"x"}{null}</>;
console.log(frag);
// A component taking no props, used without attributes or children.
function Hello(): JSX.Element {
  return "hello";
}
console.log(<Hello />);
