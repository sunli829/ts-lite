type L = "a" | "b"; type P<T> = { [K in keyof T]?: T[K] };
function g<V>(o: Partial<Record<L, V>>): V[] { return Object.values(o); }
console.log(g<number>({ a: 1 }).length);
const o: P<{ a: number; b: number }> = { b: 2 }; console.log(Object.values(o)[0].toFixed(0));
const w: Required<Partial<Record<L, number>>> = { a: 1, b: 2 }; console.log(Object.values(w)[1].toFixed(0));
const pk: Pick<{ a?: number; b: string }, "a"> = { a: 3 }; console.log(Object.values(pk)[0].toFixed(1));
let many: Partial<Record<L, string[]>> = {}; many.a = ["x"]; console.log(Object.values(many).flat().join(), Object.entries(many).length);
function h(p: { m?: Partial<Record<L, number>> }) { return Object.values(p.m ?? {}).length; } console.log(h({}), h({ m: { a: 1 } }));
const nest = (() => { const q: { z?: number } = { z: 4 }; return () => Object.values(q).map((n) => n.toFixed(0)).join(); })(); console.log(nest());
const mx = Math.max(...Object.values(o)); console.log(mx);
export {};
