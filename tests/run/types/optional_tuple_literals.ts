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
