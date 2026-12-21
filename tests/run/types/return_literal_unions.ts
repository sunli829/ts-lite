// An inferred result keeps a union of literals (`b ? "a" : "b"`); a single
// literal widens, as in TypeScript.
type Align = "left" | "right" | "center";
const align = (b: boolean) => (b ? "left" : "right");
const a: Align = align(true);
function k(b: boolean) { return b ? "a" : "b"; }
const x: "a" | "b" = k(false);
const h = () => "x";
const s: string = h();
console.log(a, x, s);
