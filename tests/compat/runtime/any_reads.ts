// Reading, adding, spreading and calling values of type `any`.
const values: any[] = [1, "1", true, null, undefined, 2.5, [1, 2], { a: 1 }, NaN, -0, { valueOf: () => 3 }];
const row: string[] = [];
for (const a of values) for (const b of values) row.push(String(a + b));
console.log(row.join("|"));
console.log((1n as any) + (2n as any), ("x" as any) + (3n as any));

// Spreads: what has accessors, symbols, more properties than its type, no properties.
const sym = Symbol("s");
let reads = 0;
const sources: any[] = [
  { a: 1, b: "x", c: null },
  JSON.parse('{"z":1,"2":2,"1":1,"nested":{"deep":[1]}}'),
  { get got() { reads++; return reads; }, after: true },
  { before: 1, [sym]: "symbol", after: 2 },
  { left: undefined, out: 0 },
  [7, 8],
  "text",
  5,
  null,
  undefined,
  new (class P { x = 1; #hidden = 2; get g() { return this.#hidden; } m() { return 1; } })(),
  Object.assign({ typed: 1 } as any, { added: 2 }),
];
for (const source of sources) {
  const one: any = { ...source };
  const two: any = { first: 0, ...source, last: 1 };
  const three: any = { ...source, ...source, a: "over" };
  console.log(JSON.stringify(one), Object.keys(two).join(), JSON.stringify(three), one[sym]);
}
console.log(reads);
{
  const target: any = { a: 1 };
  const big: any = {};
  for (let i = 0; i < 40; i++) big["k" + (i % 30)] = i;
  const copy: any = { ...big, ...target, k3: "three" };
  copy.a = 2;
  console.log(Object.keys(copy).length, copy.k0, copy.k3, copy.a, target.a, big.k3);
  const { k0, k1, ...rest } = copy;
  console.log(k0, k1, Object.keys(rest).length);
}

// Entries of every kind.
console.log(JSON.stringify(Object.fromEntries([["a", 1], ["b", 2], ["a", 3]])));
console.log(JSON.stringify(Object.fromEntries(new Map<string, number>([["x", 1], ["y", 2]]))));
console.log(JSON.stringify(Object.fromEntries([[1, "one"], [2.5, "more"]] as [number, string][])));
console.log(JSON.stringify(Object.fromEntries((function* (): Generator<[string, boolean]> { yield ["g", true]; })())));
const loose: any = JSON.parse('[["p",[1]],["q",null]]');
console.log(JSON.stringify(Object.fromEntries(loose)), loose[0][0], loose[1][1], loose[2], loose[0][5]);
const pair: [string, number] = ["t", 9];
const tuple: any = pair;
console.log(tuple[0], tuple[1], tuple[2], tuple["1"], tuple.length);

// Calls with more and fewer arguments than there are parameters.
const o: any = {
  base: 10,
  add(x: number, y = 5) { return this.base + x + y; },
  rest: (...xs: number[]) => xs.length,
  arrow: (x: unknown) => typeof x,
};
console.log(o.add(1), o.add(1, 2), o.add(1, 2, 3, 4, 5, 6, 7, 8), o.rest(), o.rest(1, 2, 3, 4, 5, 6, 7), o.arrow(), o.arrow("s"));
for (const f of [(): unknown => o.missing(), (): unknown => o.base(), (): unknown => (null as any).x, (): unknown => (undefined as any)[0]]) {
  try {
    console.log(f());
  } catch (e) {
    console.log((e as Error).name);
  }
}
{
  // Loops over `any` values that end early, and arrays that change meanwhile.
  const list: any = [1, "b", null, undefined, { x: 2 }];
  const seen: any[] = [];
  for (const v of list) {
    seen.push(v);
    if (seen.length === 2) list.push("late");
    if (seen.length > 20) break;
  }
  console.log(seen, seen.length);
  const numbers: any = [1.5, 2.5, 3.5];
  outer: for (const a of numbers) {
    for (const b of numbers) {
      if (b > a) continue outer;
      console.log(a, b);
    }
  }
  const failing = (xs: any): string => {
    try {
      for (const v of xs) if (v === "b") throw new Error("at " + v);
      return "none";
    } catch (e) {
      return e instanceof TypeError ? "TypeError" : (e as Error).message;
    }
  };
  console.log(failing(list), failing("abc"), failing(new Set(["b"])), failing(5), failing(null), failing({}), failing([]));
  const [p, , ...rest]: any[] = list;
  console.log(p, rest, list.length, "text".length, (list as any).length, ("text" as any).length, (list[4] as any).length);
}
