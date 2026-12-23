// `find` / `filter` with a type predicate, written or inferred (TypeScript
// 5.5: `(r) => r.name === "demo"` is `r is { name: "demo"; ... }`).
type R = { name: "home" } | { name: "demo"; demo: string } | { name: "page"; page: number };
const routes: R[] = [{ name: "home" }, { name: "demo", demo: "d1" }, { name: "page", page: 3 }];
const a = routes.find((r): r is { name: "demo"; demo: string } => r.name === "demo")?.demo ?? null;
const b = routes.find((r) => r.name === "demo")?.demo ?? null;
const c = routes.filter((r) => r.name === "page").map((r) => r.page);
const last = routes.findLast((r) => r.name !== "page")?.name;
const xs: (string | number)[] = [1, "a", 2];
const nums = xs.filter((x) => typeof x === "number").map((n) => n * 2);
const big = xs.filter((x) => typeof x === "number" && x > 1).length;
const ys: (string | undefined)[] = ["a", undefined];
const defined = ys.filter((y) => y !== undefined).map((y) => y.toUpperCase());
console.log(a, b, c, last, nums, big, defined);
