const o = { a: 1, b: "x" };
for (const [k, v] of Object.entries(o)) console.log(k, v);
console.log(Object.values(o).length, JSON.stringify(Object.entries({ p: true })));
class Pt { constructor(public x: number, public y: number) {} }
console.log(Object.values(new Pt(1, 2)).join("+"));
const fr = Object.freeze([1, 2]);
console.log(fr.length);
const t: [number, string] = [1, "a"];
console.log(JSON.stringify(t), t, `${t}`, Object.keys(t).join());
const u: [string, number | undefined, boolean] = ["x", undefined, true];
console.log(`${u}`, JSON.stringify(u), JSON.stringify({ pair: t }, null, 1));
const o2 = { a: 1, b: "x" };
console.log(JSON.stringify(Object.entries(o2)), Object.entries(o2));
