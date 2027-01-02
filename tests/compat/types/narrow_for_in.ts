// A function made in a `for...in` sees a variable of the loop as it was narrowed.
const fs: (() => number)[] = [];
const o: Record<string, string | undefined> = { a: "a", b: undefined, c: "ccc" };
for (const k in o) {
  let v: string | undefined;
  v = o[k];
  if (v === undefined) v = "none";
  fs.push(() => v.length);
}
console.log(fs.map((f) => f()).join());
export {};
