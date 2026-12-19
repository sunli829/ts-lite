// Union type aliases that refer to themselves (`type Json = ... | Json[]`),
// contextual typing through them, narrowing, generics, and JSON.parse into
// unions and records.
type Json = string | number | boolean | null | Json[] | { [k: string]: Json };

function show(j: Json, depth: number): string {
  if (j === null) return "null";
  if (typeof j === "string") return `s:${j}`;
  if (typeof j === "number") return `n:${j}`;
  if (typeof j === "boolean") return `b:${j}`;
  if (Array.isArray(j)) return `[${j.map((x) => show(x, depth + 1)).join(",")}]`;
  const parts: string[] = [];
  for (const k of Object.keys(j)) parts.push(`${k}=${show(j[k] ?? null, depth + 1)}`);
  return `{${parts.join(",")}}`;
}

const doc: Json = { name: "x", tags: ["a", 1, true, null], nested: { deep: [[1], [2, [3]]] } };
console.log(show(doc, 0));
const arr: Json[] = [];
arr.push(1, "two", [3]);
console.log(show(arr, 0));
const parsed = JSON.parse('{"a":[1,{"b":false}]}') as Json;
console.log(show(parsed, 0));

type List = null | { head: number; tail: List };
function sum(l: List): number {
  return l === null ? 0 : l.head + sum(l.tail);
}
const l: List = { head: 1, tail: { head: 2, tail: { head: 3, tail: null } } };
console.log(sum(l));

type Expr = number | { op: "+" | "*"; args: Expr[] };
function evalE(e: Expr): number {
  if (typeof e === "number") return e;
  const vals = e.args.map(evalE);
  return e.op === "+" ? vals.reduce((a, b) => a + b, 0) : vals.reduce((a, b) => a * b, 1);
}
console.log(evalE({ op: "+", args: [1, { op: "*", args: [2, 3] }, 4] }));
let v: Json = 1;
v = "s";
v = [v];
console.log(JSON.stringify(v));
const rec = JSON.parse('{"x":1,"y":2}') as Record<string, number>;
console.log(rec["x"]! + rec["y"]!);
const mixed = JSON.parse('[1,"a",true,null,[2]]') as (number | string | boolean | null | number[])[];
console.log(mixed.length, typeof mixed[0], typeof mixed[1], typeof mixed[2], mixed[3], JSON.stringify(mixed[4]));
function id<T>(x: T): T { return x; }
function first<T>(xs: T[]): T | undefined { return xs[0]; }
function wrap<T>(x: T): { v: T } { return { v: x }; }
const j2: Json = [1, ["a"]];
const a = id(j2);
const b = id<Json>([2]);
const c = first([j2, 3]);
const w = wrap(j2);
const m = new Map<string, Json>();
m.set("k", { z: [true] });
const opt: Json | undefined = m.get("k");
const xs: Json[] = [j2, a, b];
const filtered = xs.filter((x) => Array.isArray(x));
console.log(JSON.stringify([a, b, c, w, opt, filtered]));
interface Box { val: Json; }
const bx: Box = { val: { q: [1, { r: "s" }] } };
console.log(JSON.stringify(bx));
const parsedBox = JSON.parse('{"val":{"q":[1]}}') as Box;
console.log(JSON.stringify(parsedBox.val));
let acc2: Json = 0;
for (let i = 0; i < 3; i++) acc2 = [acc2];
console.log(JSON.stringify(acc2));
function depth2(x: Json): number {
  return Array.isArray(x) ? 1 + Math.max(0, ...x.map(depth2)) : 0;
}
console.log(depth2(acc2));
