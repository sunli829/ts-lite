// nsh-core/nshs#58: not optional, beside the same properties that are.
const b: { m: Partial<Record<"a", number>> } = { m: { a: 1 } };
type P = { a: number | undefined };
const t = (o: P): (number | undefined)[] => { const r = Object.values(o); const f: (number | undefined)[] = r; return f; };
console.log(t({ a: undefined }).length);
const red = Object.values({ a: undefined } as P).reduce<number>((s, v) => s + (v ?? 10), 0); console.log(red);
const g = (o: P) => Object.values(o).map((v) => v === undefined ? "none" : v.toFixed(1)); console.log(g({ a: undefined }).join(), g({ a: 2 }).join());
const s = new Set(Object.values({ a: 1 } as P)); console.log(s.has(undefined));
