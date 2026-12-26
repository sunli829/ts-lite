// Accessors and properties added to objects in `console.log`.
const o: any = { a: 1 };
Object.defineProperty(o, "g", { get() { return 5; }, enumerable: true });
Object.defineProperty(o, "h", { value: 7, enumerable: false });
Object.defineProperty(o, "gs", { get() { return 5; }, set(v: any) {}, enumerable: true });
Object.defineProperty(o, "s", { set(v: any) {}, enumerable: true });
Object.defineProperty(o, "hg", { get() { return 1; }, enumerable: false });
console.log(o);
class P { x = 1; }
const p: any = new P(); p.extra = "e"; console.log(p);
class F { constructor(public n: number) {} }
const f: any = new F(2); f.more = [1, 2]; f.f = () => 1; console.log(f); console.log([f]);
Object.defineProperty(f, "hid", { value: 1, enumerable: false }); console.log(f);
const lit = { a: 1, get x() { return 1; }, set y(v: number) {}, get z() { return 1; }, set z(v: number) {} };
console.log(lit);
const arr: any = [1, 2]; arr.foo = "x"; console.log(arr);
const e: any = new Error("boom"); e.code = "A"; console.log(String(e)); 
e.stack = "Error: boom\n    at x"; console.log(e);
const m: any = new Map([[1, 2]]); m.q = 1; console.log(m);
const cy: any = { n: 1 }; cy.self = cy; console.log(cy);
class A { #p = 1; y = 2; get v() { return 3; } } const a: any = new A(); a["odd key"] = { d: { e: { f: 1 } } }; console.log(a);
