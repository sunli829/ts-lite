const s: Iterable<string> = "ab";
for (const ch of s) console.log(ch);
function f<T>(src: readonly T[] | Iterable<T>, g: (v: T) => number): number { let n = 0; for (const x of src as Iterable<T>) n += g(x); return n; }
console.log(f("ab", (c) => c.charCodeAt(0)));
