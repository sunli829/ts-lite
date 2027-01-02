// Tuples of numbers or booleans used as tuples of `any`, `unknown` or unions.
export {};
const pair: [number, number] = [1, 2];
const flags: [boolean, boolean] = [true, false];
const anys: [any, any] = pair;
const unknowns: [unknown, unknown] = flags;
const unions: readonly [number | string, string | number] = pair;
console.log(anys[0], anys[1], typeof anys[0], unknowns[0], unknowns[1], unions[0], unions[1]);
anys[0] = 5;
console.log(anys, pair, pair[0] + 1);
const [a, b] = anys;
console.log(a, b, [...anys], anys.length);
const pairs: [number, number][] = [
  [1, 2],
  [3, 4],
];
for (const [k, v] of pairs as [any, any][]) console.log(k, v);
const inside: { at: [unknown, unknown] } = { at: pair };
console.log(inside.at[1]);
function first(x: [any, any]): any {
  return x[0];
}
const dynamic: any = pair;
console.log(first(pair), first(flags), first(["a", 1]), first(dynamic), first([{ n: 1 }, null]));
// Made by others: the entries of a map, and what a generator gives.
function copy(x: Iterable<readonly [any, any]>): [any, any][] {
  const out: [any, any][] = [];
  for (const e of x) out.push([e[1], e[0]]);
  return out;
}
const numbers: any = new Map([[1, 2]]);
console.log(copy(numbers), copy(new Map([["x", true]])), new Map(numbers));
function* made(): Generator<[number, number]> {
  yield [7, 8];
}
const given: any = made();
console.log(copy(given));
let sum = 0;
for (let i = 0; i < 1000; i++) {
  const p: [any, any] = i % 2 === 0 ? pair : ["3", 4];
  sum += Number(p[0]) + p[1];
}
console.log(sum);
