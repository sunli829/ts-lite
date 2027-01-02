// nsh-core/nshs#61: the same array, also when the function keeps it.
type S = { x: number } | { y: number };
class C { l = [{ x: 1 }, { y: 2 }]; get() { return this.l; } }
const c = new C(); let a: S[] = []; a = c.get(); c.l.push({ x: 5 }); console.log(a.length);
const b: S[] = c.get(); (b[0] as { x: number }).x = 42; console.log(c.l[0].x);
