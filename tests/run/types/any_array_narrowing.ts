// `Array.isArray` on an `any` value keeps it `any` (as tsc, whose
// `x is any[]` reads the same at run time): reads and the `false` branch
// work. Conditional types on `any` take both branches, and everything
// extends `any` / `unknown`. An array of numbers converts to `any[]` as
// a new array of boxed elements.
function show(v: any): string {
  if (Array.isArray(v)) {
    const xs: any[] = v;
    const parts: string[] = [];
    for (const x of xs) parts.push(show(x));
    return "[" + parts.join(", ") + "]";
  }
  if (typeof v === "function") return "fn:" + show(v());
  return JSON.stringify(v);
}
function len(v: any): number {
  if (Array.isArray(v)) {
    return v.length;
  }
  return -1;
}
const xs: any = [1, 2];
console.log(show([1, 2]), show(["a", [true]]), show(() => [3]), len(xs), len("s"));
type Pick1<T> = T extends string ? "s" : "o";
const a: Pick1<any> = "s";
const b: Pick1<any> = "o";
type Top<T> = T extends unknown ? 1 : 2;
const c: Top<number> = 1;
console.log(a, b, c);
