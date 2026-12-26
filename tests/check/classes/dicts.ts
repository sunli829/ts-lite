// Errors around dictionaries.
const d: Record<string, number> = { a: 1 };
const n: number = d.a + 1; // (`T`, as in TypeScript)
const e: Record<boolean, number> = {};
const f = "a" in [1, 2];
const g: Record<string, number> = { a: "x" };
