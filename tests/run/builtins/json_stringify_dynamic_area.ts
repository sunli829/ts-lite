// `JSON.stringify` lists the data properties of an object's dynamic area
// after its fields, in the order they were added (accessors are left out).
const out: any = {};
for (const k of ["name", "node", "n"]) out[k] = k === "node" ? { group: "inline" } : k;
console.log(JSON.stringify(out));
const p: any = { a: 1 };
p.b = [true, null];
Object.defineProperty(p, "g", { get: (): number => 2, enumerable: true });
console.log(JSON.stringify(p));
