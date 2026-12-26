// `const ds = []` filled with object literals and passed as `D[]`: made as
// `D`s (TypeScript checks the array's type against `D[]` structurally).
interface Deco { from: number; to?: number | null; kind: "inline" | "node"; attrs?: Record<string, unknown> | null; side?: number | null }
function setDecos(name: string, ds: Deco[]): void { console.log(name, ds.length, ds[0].kind, ds[0].attrs, ds[1].side); }
function sel(n: number) {
  const tints = [];
  for (let pos = 0; pos < n; pos++) {
    tints.push({ from: pos, to: pos + 1, kind: "node" as const, attrs: { class: "x" } });
  }
  setDecos("a", tints);
}
sel(2);
