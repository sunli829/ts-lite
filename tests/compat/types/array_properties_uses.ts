type R<T> = T & { error?: string };
class Box { items: R<number[]> = [1, 2]; get err() { return this.items.error ?? "-"; } }
const b = new Box(); b.items.error = "e"; console.log(b.err, b.items.length);
b.items = [3, 4, 5]; console.log(b.err, b.items.reverse().join());
const mixed: (string | number)[] & { tag?: number } = ["a", 1]; mixed.tag = 4; mixed.push(2); console.log(mixed.tag! + mixed.length, mixed.filter((x) => typeof x === "number").length);
function f(x: string | R<string[]>): string { return Array.isArray(x) ? x.join("+") + (x.error ?? "") : x; }
console.log(f("s"), f(["p", "q"]));
function g(x: R<string[]> | null) { return x?.error ?? x?.[0] ?? "nil"; }
console.log(g(null), g(["z"]));
let i = 1; const r: R<number[]> = [5, 6]; console.log(r[i], r.at(-1), r.indexOf(6), i in r);
r[i] = 9; r[0]++; console.log(r.join());
const copy = [...r]; console.log(copy.length, r.concat([1]).length, r.slice(1).length);
const ro: readonly string[] & { error?: string } = ["m"]; console.log(ro[0], ro.error);
const un: unknown = r; console.log(Array.isArray(un));
const fnv = (xs: R<string[]>) => xs.length; const h: (xs: string[]) => number = fnv; console.log(h(["a", "b"]));
const arrs: R<number[]>[] = [[1], r]; console.log(arrs.map((a) => a.length + (a.error ?? "")).join());
type O = { list: R<string[]> }; const o: O = JSON.parse('{"list":["a","b"]}'); console.log(o.list.error, o.list.length);
o.list.error = undefined; console.log(Object.keys(o.list).join());
export {};
