// nsh-core/nshs#42
const labels = { en: "Hello", zh: "你好" };
const language = (): string | undefined => undefined; // none chosen yet
console.log(labels[language() as keyof typeof labels] ?? labels.en);

{
  type K = "a" | "b";
  const key = (s: string | null | undefined) => s as K;
  console.log(key("a"), key(undefined) === undefined, key("zz"));
}

// A key that is kept in a variable or passed on names nothing either.
type Lang = keyof typeof labels;
const counts: Record<Lang, number> = { en: 1, zh: 2 };
const chosen = language() as Lang;
const text = (l: Lang): string => labels[l] ?? labels.en;
console.log(labels[chosen] ?? "none", counts[chosen] ?? 0, text(chosen), text("zh"), counts["zh" as Lang]);
const saved = JSON.parse("{}") as { lang: Lang };
console.log(labels[saved.lang] ?? "none", counts[saved.lang] === undefined);

counts[chosen] = 5;
counts[chosen]++;
console.log(counts.en, counts.zh);
export {};
