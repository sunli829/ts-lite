// `unknown` as a function type: converted as `any` is (an adapter).
const m = new Map<string, unknown>();
m.set("f", (): number => 41);
m.set("g", (n: number): string => `n=${n}`);
const f = m.get("f") as () => number;
const g = m.get("g") as (n: number) => string;
console.log(f() + 1, g(2));
const h = m.get("missing") as (() => number) | undefined;
console.log(h === undefined);
