// Standard functions written in the prelude over the static types of their
// arguments (design doc 11.14, D4): `Object.*`, `concat`, `Promise.all` /
// `allSettled`, and the language features they rely on.

class P {
  x = 1;
  y = "s";
}
const p = new P();
const d: Record<string, number> = { a: 1, b: 2 };
const o = { a: 1, b: "x", c: true };

// Object.keys / values / entries on classes, object literals, dictionaries.
console.log(Object.keys(p).join(","), Object.keys(d).join(","), Object.keys(o).join(","));
console.log(Object.values(d).join(","), Object.values(o).join(","));
for (const [k, v] of Object.entries(o)) {
  console.log(k, v);
}
for (const [k, v] of Object.entries(d)) {
  console.log(k, v + 1);
}

// hasOwn and `in` with keys known only at run time.
const key: string = "c";
console.log(Object.hasOwn(o, "b"), Object.hasOwn(o, "z"), Object.hasOwn(d, "a"));
console.log(Object.hasOwn(o, key), key in o, key in p);
console.log(Object.is(NaN, NaN), Object.is(0, -0), Object.is("a", "a"), Object.is(p, p));

// `for...in` over an object variable: one body per field, `o[k]` typed.
function sumNumbers<O>(obj: O): number {
  let total = 0;
  for (const k in obj) {
    const v = obj[k];
    if (typeof v === "number") {
      total += v;
    }
  }
  return total;
}
console.log(sumNumbers({ a: 1, b: "x", c: 41 }));
// Over a dictionary: `d[k]` is the value type.
let s = 0;
for (const k in d) {
  s += d[k];
}
console.log(s);

// concat: each argument by its static type.
const a = [1, 2];
console.log(a.concat(3, [4, 5], []).join(","), a.concat().length);
const mixed: number | number[] = Math.random() < 2 ? [6, 7] : 8;
console.log(a.concat(mixed).join(","));
console.log(["x"].concat(["y"], "z").join("|"));

// Promise.all / allSettled: tuple-precise results.
async function main(): Promise<void> {
  const [n, str] = await Promise.all([Promise.resolve(1), "x"]);
  console.log(n + 1, str.length);
  const [r1, r2] = await Promise.allSettled([
    Promise.resolve(1),
    Promise.reject<string>(new Error("no")),
  ]);
  if (r1.status === "fulfilled") {
    console.log(r1.value + 1);
  }
  if (r2.status === "rejected") {
    console.log(r2.reason.message);
  }
  const xs = [Promise.resolve(1), Promise.resolve(2)];
  const all = await Promise.allSettled(xs);
  console.log(all.length, all[0].status);
  console.log((await Promise.all([])).length);
}
main();
