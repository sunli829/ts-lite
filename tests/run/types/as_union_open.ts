class W { get title(): string { return "w"; } }
type Row = { week: number } | { title: string; detail: string };
const rows: Row[] = [{ week: 1 }, { title: "a", detail: "b" }];
const r1 = () => rows[1];
console.log((r1() as { title: string }).title, new W().title);
