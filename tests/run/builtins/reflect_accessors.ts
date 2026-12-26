// Accessors and properties that are not enumerable, on `any` values.
const o: any = JSON.parse('{"a":1}'); Object.defineProperty(o, "x", { get() { return 1; }, enumerable: true }); Object.defineProperty(o, "h", { value: 2 , configurable: true});
console.log("x" in o, "h" in o, "a" in o, "z" in o, Object.keys(o), o.x);
const p: any = {}; Object.defineProperty(p, "x", { get() { return 1; } }); console.log("x" in p, Object.hasOwn(p, "x"), Object.hasOwn(o, "x"));
Object.defineProperty(p, "y", { set(v: number) {}, enumerable: true }); console.log(p, p.y, Object.keys(p));
class C { a = 1; m() {} get g() { return 1; } } const c: any = new C(); c.k = 1; console.log("a" in c, "m" in c, "g" in c, "k" in c, Object.keys(c));
console.log(JSON.stringify({ a: [1, { b: undefined, c: null }], d: "x" }, null, 2), JSON.stringify({ a: 1, b: 2 }, ["b"]), JSON.stringify(undefined), JSON.stringify([1], null, "--"));
console.log(o); const s: any = { ...o }; console.log(s, Object.hasOwn(p, "zz"), Object.entries(o)); for (const k in o) console.log(k);
const j: any = JSON.parse('{"a":1}'); Object.defineProperty(j, "h", { value: 2 }); console.log(JSON.stringify(j), j.h);
