interface Item { name: string; price: number; tags?: string[] }
interface Order { id: number; items: Item[]; note: string | null; paid: boolean }
const o = JSON.parse<Order>('{"id": 7, "items": [{"name": "a", "price": 1.5}, {"name": "b", "price": 2, "tags": ["x","y"], "extra": {"k": [1,2]}}], "note": null, "paid": true}');
console.log(o.id + 1, o.items.length, o.items[0].name, o.items[1].price * 2, o.note, o.paid);
console.log(o.items[0].tags, o.items[1].tags);
console.log(JSON.stringify(o));
const xs = JSON.parse<number[]>("[1, 2.5, -3e2]");
console.log(xs);
const t = JSON.parse<{ a: (number | null)[]; s: string }>('{"s": "hi", "a": [1, null, 3]}');
console.log(t.a, t.s);
const n = JSON.parse<number | undefined>("42");
console.log(n);
for (const bad of ['{"id": "7", "items": [], "note": null, "paid": true}', '{"id": 1, "items": [{"name": 3, "price": 1}], "note": null, "paid": true}', '{"id": 1,', '[1]']) {
  try { JSON.parse<Order>(bad); } catch (e) { console.log((e as Error).name + ": " + (e as Error).message); }
}
// A missing property is `undefined`, as in JavaScript.
const partial = JSON.parse<Order>('{"id": 1, "items": [], "paid": true}');
console.log(partial.note, partial.note === undefined);
const a = JSON.parse<{ q: number }>(`{"q": 1}`);
console.log(a.q);

interface Tree { v: number; kids: Tree[]; next?: Tree }
function sum(t: Tree): number { let s = t.v; for (const k of t.kids) s += sum(k); if (t.next) s += sum(t.next); return s; }
let src = '{"v": 1, "kids": [{"v": 2, "kids": []}, {"v": 3, "kids": [{"v": 4, "kids": []}], "next": {"v": 5, "kids": []}}]}';
let total = 0;
for (let i = 0; i < 50; i++) total += sum(JSON.parse<Tree>(src));
console.log(total);

// Types that values cannot be parsed into: a `TypeError` when called.
interface WithMethod { f(): void }
interface HasFn { cb: () => void }
try { JSON.parse<WithMethod>("{}"); } catch (e) { if (e instanceof Error) console.log(e.name + ": " + e.message); }
try { JSON.parse<HasFn[]>("[]"); } catch (e) { if (e instanceof Error) console.log(e.name + ": " + e.message); }
// Primitives straight from the parser.
console.log(JSON.parse<number>("2.5") * 2, JSON.parse<number>("7") + 1, JSON.parse<boolean>("false"));

// Unions: a value is read as the first member of its JSON kind.
const u = JSON.parse<(string | number | boolean | Item | number[])[]>('["a", 1, true, {"name": "n", "price": 2}, [3]]');
console.log(typeof u[0], typeof u[1], typeof u[2], JSON.stringify(u[3]), u[4]);
console.log(JSON.parse<string | number>("1"), JSON.parse<string | number>('"1"'));
// Records: every property, in order.
const r = JSON.parse<Record<string, number[]>>('{"b": [1], "a": [2, 3]}');
console.log(Object.keys(r), r["a"]!.length);
for (const bad of ['[null]', '[{"name": 1}]', '["x", [true]]']) {
  try { JSON.parse<(string | Item | number[])[]>(bad); } catch (e) { console.log((e as Error).name + ": " + (e as Error).message); }
}
try { JSON.parse<Record<string, number>>('{"a": 1, "b": "2"}'); } catch (e) { console.log((e as Error).name + ": " + (e as Error).message); }
try { JSON.parse<Record<string, number>>('[1]'); } catch (e) { console.log((e as Error).name + ": " + (e as Error).message); }
