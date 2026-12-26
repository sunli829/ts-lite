// Array literals where a tuple may be expected (`[number, number] |
// undefined`, a union's member) are tuples.
const lo = () => 1;
const hi = () => 9;
const a: [number, number] | undefined = [lo(), hi()];
const b: [number, string] | null = [lo(), "x"];
type Scale =
  | { type: "point"; reverse?: boolean }
  | { type: "linear"; domain?: [number, number]; reverse?: boolean }
  | { type: "band"; domain?: string[]; reverse?: boolean };
function plot(p: { xScale?: Scale }): string {
  const s = p.xScale;
  return s && s.type === "linear" && s.domain ? `${s.domain[0]}..${s.domain[1]}` : "-";
}
console.log(a, b, plot({ xScale: { type: "linear", domain: [0, hi()] } }));
// Of a union of tuples of one length, the one the literal is.
type Tag = ["stock", "In stock"] | ["shipping", "Free shipping"] | ["sale", "On sale"];
const tags: Tag[] = [
  ["shipping", "Free shipping"],
  ["sale", "On sale"],
];
const one: Tag = ["stock", "In stock"];
console.log(tags.map((t) => t[1]).join("; "), one[0]);
