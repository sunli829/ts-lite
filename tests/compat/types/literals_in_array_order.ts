type S = { x: number } | { y: string };
const mk = (n: number) => [{ x: n }, { y: "s" + n }];
let total = 0;
for (let i = 0; i < 20000; i++) { const l: S[] = mk(i); for (const s of l) total += "x" in s ? s.x : s.y.length; }
console.log(total);
const plain = mk(3); console.log(plain[0].x, plain[0].y, plain[1].y?.length);
const l: S[] = plain; const [p, q] = l; console.log("x" in p ? p.x : 0, "y" in q ? q.y : "");
l.sort((a, b) => ("x" in a ? 1 : 0) - ("x" in b ? 1 : 0)); console.log(JSON.stringify(plain));
l.length = 1; console.log(plain.length, l.some((s) => "y" in s));
const spread = [...l, { x: 4 }]; console.log(spread.length);
type D = { a: number; b?: string } | { c: boolean };
const d = () => [{ a: 1 }, { a: 2, b: "q" }, { c: true }]; const ds: D[] = d(); console.log(ds.map((v) => "c" in v ? String(v.c) : v.a + (v.b ?? "-")).join());
type N = { box: { w: number } } | { pad: number[] }; const ns = () => [{ box: { w: 1 } }, { pad: [1, 2] }]; const nn: N[] = ns(); for (const n of nn) console.log("box" in n ? n.box.w : n.pad.length);
export {};
