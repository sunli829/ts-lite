// A generic call whose lambda returns a nullable union, nested (as nsh's
// compiled JSX: `component(() => Card({ children: ... }))`): the expected
// type's `null` / `undefined` stay in the lambda's context, so each level
// is checked once (otherwise 3^depth checks).
class V {
  tag = "v";
}
type Element = V | ArrayElement | (() => Element) | string | number | null | undefined;
interface ArrayElement extends Array<Element> {}
function component<R>(render: () => R): R {
  return render();
}
let cards = 0;
function Card(props: { title: string; children?: Element }): Element {
  cards++;
  return props.children === undefined ? null : new V();
}
const r: Element = component(() => Card({ title: "t13", children: [component(() => Card({ title: "t12", children: [component(() => Card({ title: "t11", children: [component(() => Card({ title: "t10", children: [component(() => Card({ title: "t9", children: [component(() => Card({ title: "t8", children: [component(() => Card({ title: "t7", children: [component(() => Card({ title: "t6", children: [component(() => Card({ title: "t5", children: [component(() => Card({ title: "t4", children: [component(() => Card({ title: "t3", children: [component(() => Card({ title: "t2", children: [component(() => Card({ title: "t1", children: [component(() => Card({ title: "t0", children: [new V(), "x"] })), "x"] })), "x"] })), "x"] })), "x"] })), "x"] })), "x"] })), "x"] })), "x"] })), "x"] })), "x"] })), "x"] })), "x"] })), "x"] }));
console.log(cards, r instanceof V);
