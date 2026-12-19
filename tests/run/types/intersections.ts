// Intersection types: object types and interfaces merge; a primitive with
// object types (a "branded" primitive) is the primitive.
type A = { a: number };
type B = { b: string };
type AB = A & B;
const ab: AB = { a: 1, b: "x" };
console.log(ab.a, ab.b);
interface Named { name: string; greet(): string }
interface Aged { age: number }
type Person = Named & Aged;
const p: Person = { name: "n", age: 3, greet() { return "hi " + this.name; } };
console.log(p.greet(), p.age);
type Id = string & { readonly __brand: "Id" };
const id = "u1" as Id;
const s: string = id;
console.log(s, id.length);
function merge<T extends object, U extends object>(t: T, u: U): T & U { return { ...t, ...u }; }
const m = merge({ a: 1 }, { b: "x", c: true });
console.log(m.a, m.b, m.c);
function f(x: A & { extra?: number }): number { return x.a + (x.extra ?? 0); }
console.log(f({ a: 1 }), f({ a: 1, extra: 2 }));
const nested: { o: { x: number } } & { o: { y: number } } = { o: { x: 1, y: 2 } };
console.log(nested.o.x + nested.o.y);
