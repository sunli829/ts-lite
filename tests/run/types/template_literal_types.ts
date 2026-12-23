type Tag = "p" | "h1" | "h2" | "h3";
function tag(on: (l: number) => boolean): Tag[] {
  for (const level of [1, 2, 3] as const) if (on(level)) return [`h${level}`];
  return ["p"];
}
console.log(tag((l) => l === 2).join(), tag(() => false).join());
function kinds(q: boolean): string[] {
  const lists = [{ kind: "bullet" }, { kind: "ordered" }];
  return [...lists.slice(0, 1).map((l) => l.kind), ...(q ? (["quote"] as const) : [])];
}
console.log(kinds(true).join(), kinds(false).join());
const t = (q: boolean) => (q ? [] : (["a", "b"] as const));
console.log(t(true).length, t(false).join());
const s: `x-${1 | 2}` = `x-${Math.random() > 2 ? 1 : 2}`;
console.log(s);
