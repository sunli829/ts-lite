interface Deco { range: number; style?: { backgroundColor?: string; color?: string } | null; ruler?: { lane: "left" | "right" } }
const lits = () => [{ range: 1, color: "#fff" }, { range: 2, color: "#000" }];
const out: Deco[] = [{ range: 0, ruler: { lane: "right" } }];
out.push(...lits().map(({ range, color }) => ({ range, style: { backgroundColor: `${color}40` } })));
console.log(out.length, out.map((d) => d.style?.backgroundColor ?? d.ruler?.lane).join());
