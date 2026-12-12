// Errors around dictionaries.
const d: Record<string, i32> = { a: 1 };
const n: i32 = d.a + 1;
const e: Record<boolean, i32> = {};
const f = "a" in [1, 2];
const g: Record<string, i32> = { a: "x" };
