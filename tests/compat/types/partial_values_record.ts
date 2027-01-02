// nsh-core/nshs#58
type Lang = "en" | "zh";
const names: Partial<Record<Lang, string>> = { en: "Coast" };
const upper = (s: string): string => s.toUpperCase();
for (const name of Object.values(names)) console.log(upper(name));
console.log(Object.entries(names).map(([lang, name]) => lang + upper(name)).join());
