// nsh-core/nshs#66
const words = {
  en: { filter: "Filter", count: "Count" },
  zh: { filter: "过滤", count: "数" },
} as const;
type Lang = keyof typeof words;
type Key = keyof (typeof words)["en"];
const tr = (lang: Lang, key: Key): string => words[lang][key];
console.log(tr("zh", "count"), tr("en", "filter"));

type Shape = { kind: "a"; size: number } | { kind: "b"; size: string };
const read = (s: Shape, key: "kind" | "size"): string | number => s[key];
console.log(read({ kind: "a", size: 1 }, "size"), read({ kind: "b", size: "x" }, "kind"));

{
class C1 { x = 1; y = "a"; } 
const rd = (o: C1 | { x: string; y: boolean }, k: "x" | "y"): string => typeof o[k];
console.log(rd(new C1(), "x"), rd({ x: "s", y: true }, "y"));
type Sh = { kind: "a"; size: number } | { kind: "b"; size: string };
const ks: (keyof Sh)[] = ["kind", "size"];
const sh: Sh[] = [{ kind: "a", size: 2 }, { kind: "b", size: "w" }];
console.log(sh.map((s) => ks.map((k) => s[k]).join("-")).join());
}
export {};
