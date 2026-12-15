interface Item { name: string; price: number; tags?: string[] }
interface Order { id: i32; items: Item[]; note: string | null; paid: boolean }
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
for (const bad of ['{"id": "7", "items": [], "note": null, "paid": true}', '{"id": 1, "items": [{"name": 3, "price": 1}], "note": null, "paid": true}', '{"id": 1, "items": [], "paid": true}', '{"id": 1,', '[1]']) {
  try { JSON.parse<Order>(bad); } catch (e) { console.log((e as Error).name + ": " + (e as Error).message); }
}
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
try { JSON.parse<string | number>("1"); } catch (e) { if (e instanceof Error) console.log(e.name + ": " + e.message); }
try { JSON.parse<Record<string, number>>("{}"); } catch (e) { if (e instanceof Error) console.log(e.name + ": " + e.message); }
try { JSON.parse<HasFn[]>("[]"); } catch (e) { if (e instanceof Error) console.log(e.name + ": " + e.message); }
// Primitives straight from the parser.
console.log(JSON.parse<number>("2.5") * 2, JSON.parse<i32>("7") + 1, JSON.parse<boolean>("false"));
