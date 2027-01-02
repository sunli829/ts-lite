type Key = readonly [string, ...unknown[]];
const cache = new Map<string, Key>();
function put(k: Key) { cache.set(JSON.stringify(k), k); return k[0]; }
console.log(put(["a"]), put(["b", 1, { c: 2 }]), cache.size);
for (const [n, ...rest] of cache.values()) console.log(n.toUpperCase(), rest.length);
type Cmd = [string, ...(string | number)[]];
const cmds: Cmd[] = [["ls", "-l"], ["sleep", 3]];
for (const c of cmds) { const [name, ...args] = c; console.log(name.length, args.map(String).join("|")); }
const push = (c: Cmd, x: number): number => c.push(x);
console.log(push(cmds[0], 9), cmds[0].join());
function t(...args: [number, ...string[]]) { return args[0].toFixed(1) + args.length; }
console.log(t(1), t(2, "a", "b")); const list: [number, ...string[]] = [3, "x"]; console.log(t(...list));
const k2 = cmds.find((c) => c[0] === "sleep"); console.log(k2?.[0].length, k2?.[1]);
const first = <T,>(xs: [T, ...T[]]): T => xs[0]; console.log(first([1, 2]), first(["s"]));
const u: unknown[] = cmds[1]; console.log(u.length);
let i = 0; console.log(cmds[1][i]); 
const two: [string, number, ...boolean[]] = ["a", 1, true, false]; const [x, y, z] = two; console.log(x.length + y, z);
const opt: [string, number?, ...boolean[]] = ["a"]; console.log(opt[0].length, opt[1]);
const swap = (k: [string, ...number[]]): [string, ...number[]] => [k[0] + "!", ...k.slice(1) as number[]]; console.log(swap(["a", 1, 2]).join());
switch (two[0]) { case "a": console.log("case"); }
if (typeof key(two) === "string") console.log("str"); function key(k: [string, ...unknown[]]) { return k[0]; }
export {};
