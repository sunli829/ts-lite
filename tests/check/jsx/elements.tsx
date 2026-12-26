// JSX attributes and children are checked against the component's props.
declare namespace JSX {
  type Element = string | number | null;
}
function Row(props: { n: number; flag?: boolean }): JSX.Element {
  return props.n;
}
function Text(props: { children: string }): JSX.Element {
  return props.children;
}
const a = <Row n="1" />;
const b = <Row n={1} nope />;
const c = <Row />;
const d = <Text>{1}</Text>;
