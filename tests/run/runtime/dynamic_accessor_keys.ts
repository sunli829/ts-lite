// The keys of an object with properties defined by `Object.defineProperty`:
// an accessor by its name, a property that is not enumerable left out.
const d: any = { y: 1 };
Object.defineProperty(d, "z", { get: () => 3, enumerable: true });
Object.defineProperty(d, "w", { value: 4, enumerable: false });
console.log(Object.keys(d).join(","));
for (const k in d) console.log(k, d[k]);
console.log(d.w);
