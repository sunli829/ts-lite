// nsh-core/nshs#59
type Reply<T> = T & { error?: string; code?: number };
const ok = JSON.parse('["x","y"]') as Reply<string[]>;
console.log(ok.length, ok[0], ok.error, ok.code, ok.map((s) => s + "!").join());
for (const s of ok) console.log(s);
const plain: string[] = ok;
plain.push("z");
console.log(ok.length, JSON.stringify(ok));
ok.error = "late";
ok.code = 3;
console.log(ok.error, ok.code! + 1, ok.length);
const made: number[] & { label?: string } = [1, 2];
made.label = "two";
console.log(made.label, made.reduce((a, b) => a + b, 0), [...made, 3].join());
function first<T>(xs: T[] & { note?: string }): string { return `${xs.length} ${xs.note ?? "none"}`; }
console.log(first([1]), first(made as number[]));
const back: readonly number[] = made;
console.log(back === made, Array.isArray(made), typeof made, made instanceof Array);
const { length, label } = made;
console.log(length, label);
const some: Reply<string[]> | undefined = ok.length > 1 ? ok : undefined;
console.log(some?.error, some?.length);
type Rows = { id: number }[] & { total?: number };
const rows = JSON.parse('[{"id":4}]') as Rows;
console.log(rows[0].id, rows.total === undefined, "total" in rows);
