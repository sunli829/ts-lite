// `typeof x === "..."` decided from the type when it can be, as a type test
// on unions, and in instances of generic functions where it narrows the
// parameter to `never`.

function describe<T>(k: T): string {
  if (typeof k === "string") return "s:" + k.length;
  if (typeof k === "number") return "n:" + (k + 1);
  if (typeof k === "boolean") return "b:" + (k ? 1 : 0);
  return "other";
}
console.log(describe("abc"), describe(41), describe(true), describe([1]), describe<number | boolean>(false));

const v: number | string | undefined = Math.random() > 2 ? "s" : Math.random() > 2 ? undefined : 4;
console.log(typeof v === "number", typeof v === "string", typeof v === "undefined", typeof v !== "number");
console.log(typeof v === "boolean", typeof v === "object", "number" === typeof v, typeof v);

const u: string | bigint = Math.random() > 2 ? "a" : -3n;
if (typeof u === "bigint") console.log("big", u);
else console.log("str", u);
const big: unknown = 7n;
const sym: unknown = Symbol("k");
console.log(typeof big, typeof sym, typeof u);

const keys = new Map<number | boolean | string, number>();
keys.set(1, 10).set(true, 20).set("1", 30).set(1, 11);
console.log(keys.get(1), keys.get(true), keys.get("1"), keys.get(false), keys.size);

function shout<T>(x: T): string {
  if (typeof x === "string") return x.toUpperCase().trim();
  return "-";
}
console.log(shout(" hi "), shout(3));
