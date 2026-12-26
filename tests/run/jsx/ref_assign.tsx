// `ref={x}` with `x` a variable or a field that does not hold a function
// gives the element's node to it (as nsh's JSX); a function is passed as it
// is. `let x!: T;` holds `undefined` until assigned: reading it before then
// throws a `TypeError`.
declare namespace JSX {
  type Element = string;
}
class ViewRef {
  constructor(public id: number) {}
  focus(): string {
    return `focus ${this.id}`;
  }
}
function View(props: { id: number; ref?: ViewRef | ((node: ViewRef) => void) }): JSX.Element {
  const node = new ViewRef(props.id);
  if (typeof props.ref === "function") props.ref(node);
  return `<view ${props.id}>`;
}
function App(): () => string {
  let first!: ViewRef;
  let second: ViewRef | undefined;
  const refs = { third: undefined as ViewRef | undefined };
  const log = (node: ViewRef) => console.log("callback", node.id);
  console.log(<View id={1} ref={first} />, <View id={2} ref={second} />);
  console.log(<View id={3} ref={refs.third} />, <View id={4} ref={log} />);
  return () => `${first.focus()} ${second?.id} ${refs.third?.focus()}`;
}
console.log(App()());
function early(): string {
  let x!: ViewRef;
  const read = () => x.focus();
  try {
    return read();
  } catch (e) {
    return e instanceof TypeError ? "TypeError" : "other";
  }
}
console.log(early());
let total!: number;
total = 2;
console.log(total * 21);
