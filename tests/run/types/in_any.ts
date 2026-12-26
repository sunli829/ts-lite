// `in` on `any` and `object` values: fields, methods, accessors, the
// dynamic area, array indices and `length`.
const o: any = { a: 1 };
console.log("a" in o, "b" in o);
const d: any = {};
Object.defineProperty(d, "g", { get: (): number => 1, enumerable: true });
console.log("g" in d);
const xs: any = [1, 2];
console.log("length" in xs, "1" in xs, "2" in xs);
class C { x = 1; m(): void {} }
const c: any = new C();
console.log("x" in c, "m" in c, "y" in c);
const ob: object = { k: 2 };
console.log("k" in ob);
