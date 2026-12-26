// Branches that are functions one of which converts to the other: the
// conditional is of that function type (TypeScript's subtype reduction).
interface A { x: number; name?: string }
interface B { x: number; name?: string }
const fa = (p: A) => `a${p.x}`;
const fb = (p: B) => `b${p.x}${p.name ?? ""}`;
for (const h of [true, false]) {
  const f = h ? fa : fb;
  console.log(f({ x: 1, name: "n" }));
}
const g = (h: boolean) => (h ? (s: string) => s.length : (s: string) => -1);
console.log(g(true)("abc"), g(false)("abc"));
