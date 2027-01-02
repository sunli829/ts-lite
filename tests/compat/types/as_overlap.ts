// nsh-core/nshs#46
type El = { tag: string };
const show = (v: string | ((cls: string) => El)): string => (v as (cls: string) => El)("a").tag;
console.log(show((tag) => ({ tag })));

type Rarity = "rare" | "unique" | "other";
const LANGUAGES = [{ rarities: { Rare: "rare", Unique: "unique" } }, { rarities: { 稀有: "rare" } }] as const;
for (const l of LANGUAGES) console.log((l.rarities as Record<string, Rarity>)["Rare"] ?? "other");

{
  const fnOr = (x: string | (() => number)) => (x as () => number)();
  console.log(fnOr(() => 7));
  try { console.log(fnOr("s")); } catch (err) { console.log((err as Error).name); }
  type R = "rare" | "unique" | "other";
  type U = { Rare: "rare"; Unique: "unique" } | { x: "rare" };
  const f = (u: U) => (u as Record<string, R>)["Rare"] ?? "other";
  const g = (u: U): string => { const r: Record<string, R> = u; return Object.keys(r).join(); };
  console.log(f({ x: "rare" }), f({ Rare: "rare", Unique: "unique" }), g({ x: "rare" }));
}
export {};
