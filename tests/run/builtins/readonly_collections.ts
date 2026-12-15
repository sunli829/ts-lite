function first(xs: ReadonlyArray<number>): number | undefined { return xs[0]; }
console.log(first([4, 5]));
function total(prices: ReadonlyMap<string, number>): number {
  let sum = 0;
  for (const [, p] of prices) sum += p;
  prices.forEach((v, k) => { sum += v; });
  return sum + prices.size + (prices.get("a") ?? 0) + (prices.has("z") ? 100 : 0);
}
console.log(total(new Map<string, number>([["a", 1], ["b", 2]])));
function show(s: ReadonlySet<string>): string {
  const out: string[] = [];
  for (const x of s) out.push(x);
  for (const [a, b] of s.entries()) out.push(a + b);
  return out.join(",") + " " + s.size + " " + s.has("x");
}
console.log(show(new Set(["x", "y"])));
const ro: ReadonlyArray<string> = ["q"];
console.log(ro.length, ro.map((x) => x + "!").join());
const rs: ReadonlySet<number> = new Set([3, 1]);
console.log([...rs].join(), Array.from(rs).length);
const rm: ReadonlyMap<string, number> = new Map<string, number>([["k", 5]]);
rm.forEach((v, k, m) => console.log(k, v, m.size));
