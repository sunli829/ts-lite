// An object literal's properties with getters are listed by `Object.keys`
// and `for...in` (in source order), as in JS.
const h = 4;
const lit = { a: 1, get style() { return h; }, b: 2 };
console.log(Object.keys(lit).join(","));
for (const k in lit) console.log("key", k);
const any: any = lit;
const keys: string[] = [];
for (const k in any) keys.push(k);
console.log(keys.join(","), any["style"]);
