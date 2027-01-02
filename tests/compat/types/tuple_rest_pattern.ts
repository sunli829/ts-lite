// nsh-core/nshs#64: the rest of a pattern has the element type of the rest of the tuple.
type Row = [string, ...number[]];
const row: Row = ["a", 1, 2];
const [, ...copy] = row;
copy.push(4);
console.log(copy.reduce((x, y) => x + y, 0), row.length, copy.map((n) => n.toFixed(1)).join());
const [name, first, ...others] = row;
console.log(name, first, others.length);

type Flags = [string, number?, ...boolean[]];
const flags: Flags = ["o", 1, true];
const [label, count, ...on] = flags;
console.log(label, count, on.every((b) => b));

function most(...args: Row): number {
  const [, ...numbers] = args;
  return numbers.length ? Math.max(...numbers) : -1;
}
console.log(most("a"), most("b", 3, 9), most(...row));

const nested: [string, ...[number, string][]] = ["n", [1, "a"], [2, "b"]];
const [, ...pairs] = nested;
for (const [i, s] of pairs) console.log(i + 1, s.toUpperCase());

const parsed = JSON.parse('["j",1,2]') as Row;
const [key, ...values] = parsed;
console.log(key, values.reduce((s, v) => s + v, 0));
for (const [k, [head, ...tail]] of new Map<string, Row>([["k", ["v", 7]]])) console.log(k, head, tail[0] * 2);

const wide: [string, ...(string | number)[]] = row;
const [, ...mixed] = wide;
console.log(mixed.join(), wide.length);
export {};
