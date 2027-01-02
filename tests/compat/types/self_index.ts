// nsh-core/nshs#57
interface CopiedItem {
  language: "en" | "ko";
  site?: { language: CopiedItem["language"]; name: string };
}
const item: CopiedItem = { language: "en", site: { language: "ko", name: "n" } };
console.log(item.site?.language);

// Of an alias, a generic interface, a base, and a later property.
type A = { a: "x" | "y"; b?: A["a"] };
const a: A = { a: "x", b: "y" };
console.log(a.b);
interface G<T> { v: T; w?: { z: G<T>["v"] }; u: G<T>["v"][] }
const g: G<number> = { v: 1, w: { z: 2 }, u: [3] };
console.log((g.w?.z ?? 0) + g.u[0]);
interface Base { k: 1 | 2 }
interface Der extends Base { m: Der["k"]; f(x: Der["m"]): Der["k"]; }
const d: Der = { k: 1, m: 2, f(x) { return x; } };
console.log(d.f(d.m));
interface Late { first: Late["second"]; second: string }
const l: Late = { first: "q", second: "w" };
console.log(l.first.length);
export {};
