// nsh-core/nshs#64: constant tuples of elements of several types, passed to a tuple with a rest.
type Key = readonly [string, ...(string | number | { q: string })[]];
const show = (key: Key): string => key[0].toUpperCase() + JSON.stringify(key.slice(1));
console.log(show(["u", "v"] as const), show(["u", 1, { q: "z" }] as const), show(["only"] as const));
const area = (x: readonly [number, number, ...number[]]): number => x[0] * x[1] + x.length;
console.log(area([3, 4] as const), area([3, 4, 5] as const));
const flag = (x: readonly [boolean, ...string[]]): string => (x[0] ? "y" : "n") + x.slice(1).join();
console.log(flag([true, "p"] as const), flag([false] as const));
const size = (x: readonly ["a" | "b", ...("c" | "d")[]]): number => x.length;
console.log(size(["a", "c", "d"] as const));
const query = { key: ["m", 7] as const };
const [scope, ...ids] = query.key;
console.log(show(query.key), scope, ids.length);
export {};
