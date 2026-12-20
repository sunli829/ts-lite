// Indexing an object with a union of its property names, and narrowing on
// an assignment in a condition (`while ((m = re.exec(s)))`).
type Variant = "primary" | "danger" | "plain";
const variants = { primary: "bg-p", danger: "bg-d", plain: "bg-x" };
function cls(v?: Variant): string { return variants[v ?? "primary"]; }
const glyphs = { a: (n: number) => n + 1, b: (n: number) => n * 2 };
function draw(name: "a" | "b", n: number): number { return glyphs[name](n); }
console.log(cls(), cls("danger"), cls("plain"), draw("a", 3), draw("b", 3));
let m: RegExpExecArray | null;
const re = /a(b)/g;
while ((m = re.exec("ab ab"))) { console.log(m.index, m[1]); }
let f: RegExpExecArray | null;
if ((f = /x(y)/.exec("xy"))) { console.log(f[1]); }
const g = /x(y)/.exec("xy");
if (g) console.log(g[1]);
