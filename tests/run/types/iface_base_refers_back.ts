// An interface's own members are known while its bases resolve: a base may
// index the interface (`type Host = { [K in "a"]?: P[K] }`).
type HostProps = { [K in "style" | "hoverStyle"]?: Props[K] };
interface Props extends HostProps {
  style?: { color: string };
  hoverStyle?: { color: string };
  label?: string;
}
type Plain = { [K in "a" | "b"]?: number };
const p: Plain = {};
const q: Props = { label: "x" };
console.log(p.a, q.label);
