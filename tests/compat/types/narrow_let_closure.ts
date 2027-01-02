// nsh-core/nshs#53
interface Stat {
  id: string;
}
const find = (id: string): Stat | null => (id ? { id } : null);
const out: Stat[] = [];
for (const id of ["a", "", "a"]) {
  let m = find(id);
  if (!m) m = find("b");
  if (m && !out.some((o) => o.id === m.id)) out.push(m);
}
console.log(out.map((o) => o.id).join());

// New variables each time around a loop.
const nxt = (i: number): string | null => (i < 2 ? "v" + i : null);
const fs: (() => number)[] = [];
for (let i = 0; i < 3; i++) { let s = nxt(i); if (s === null) s = "long"; fs.push(() => s.length); }
console.log(fs.map((x) => x()).join());
let j = 0;
while (j < 2) { let q: string | undefined; q = j ? "a" : undefined; if (q) { const h = () => q.length; console.log(h()); } j++; }
for (let x of ["a", null]) { x = x ?? "zz"; console.log([1].map(() => x.length)[0]); }
for (const r of [1, 2]) { let acc: string | null = null; for (const u of [1, 2]) { acc = "k" + u * r; } if (acc) { console.log([0].map(() => acc.length)[0]); } }
export {};
