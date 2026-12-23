interface Cfg { configure(o?: Record<string, number> | null): string; show(x: { a: number }): unknown }
class K { configure(o?: unknown): string { return typeof o + ":" + JSON.stringify(o); } show(x: unknown): string { return JSON.stringify(x); } }
const c: Cfg = new K();
console.log(c.configure({ q: 1 }), c.configure(null), c.configure(), String(c.show({ a: 2 })));
const f: (r: Record<string, number>) => void = (x: unknown) => console.log("f", JSON.stringify(x));
f({ z: 3 });
const objs: { a: number }[] = [{ a: 1 }];
const ro: readonly unknown[] = objs;
console.log(ro.length, JSON.stringify(ro[0]));
class S { static make(o: unknown): number { return o === undefined ? 0 : 1; } }
interface Maker { make(o: { k: string }): number }
const m: Maker = S;
console.log(m.make({ k: "" }));
