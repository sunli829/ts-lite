// NaN is not equal to itself, also where a value may have several types.
const x: number | string = JSON.parse("[1]").length > 0 ? NaN : "s";
const u: unknown = x;
const a: any = x;
console.log(x !== x, x === x, u !== u, u === u, a !== a, a === a, a == a);
const list: (number | string)[] = [1, "a", x];
console.log(list.includes(NaN), list.includes(x), list.indexOf(x), list.lastIndexOf(x), list.findIndex((y) => y !== y));
const long: unknown[] = Array.from({ length: 40 }, (_, i) => i);
long.push(x, "end");
console.log(long.includes(NaN), long.indexOf(x), long.includes("end"), long.indexOf("end"));
const s = new Set<number | string>([x, NaN, "a", x]);
const m = new Map<unknown, number>([[u, 1], [NaN, 2]]);
console.log(s.size, s.has(x), m.size, m.get(x), Object.is(u, x), Number.isNaN(u));
switch (u) {
  case x:
    console.log("same");
    break;
  default:
    console.log("other");
}
const o: unknown = { a: 1 };
const t: unknown = "text";
console.log(o === o, t === t, null === (null as unknown), undefined === (undefined as unknown), (0 as unknown) === (-0 as unknown));
