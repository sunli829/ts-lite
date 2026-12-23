// An `any` value from JSON.parse converted to interfaces: nested objects,
// arrays (also of numbers), Record fields (converted once, then kept).
interface Row { id: number; name: string; tags?: string[] }
interface Page { title: string; rows: Row[]; next?: Page | null; meta: Record<string, number> }
const raw: any = JSON.parse(
  '{"title":"p1","rows":[{"id":1,"name":"a","tags":["x"]},{"id":2,"name":"b"}],"next":{"title":"p2","rows":[],"meta":{}},"meta":{"n":2}}',
);
const page: Page = raw;
console.log(page.title, page.rows.length, page.rows[0].name, page.rows[0].tags?.[0], page.rows[1].tags);
console.log(page.next?.title, page.next?.rows.length, page.meta.n);
for (const r of page.rows) console.log(r.id * 10, r.name.toUpperCase());
const one = JSON.parse('{"id":3,"name":"c"}') as Row;
console.log(one.id + 1, one.name);
interface Sel { type: string; anchor?: number }
const s: Sel = JSON.parse('{"type":"text","anchor":2}');
console.log(s.type, s.anchor);

interface Row2 { id: number; name: string }
interface Doc2 { nums: number[]; meta: Record<string, number>; byId: Record<string, Row2>; grid: number[][]; flags: boolean[] }
const d2: Doc2 = JSON.parse('{"nums":[1,2,3],"meta":{"a":1},"byId":{"k":{"id":7,"name":"z"}},"grid":[[1,2],[3]],"flags":[true,false]}');
console.log(d2.nums.length, d2.nums[1] + 1, d2.nums.reduce((a, b) => a + b, 0));
d2.nums.push(4);
console.log(d2.nums.length, d2.nums.join(","));
d2.meta["b"] = 5;
console.log(d2.meta.a, d2.meta["b"], Object.keys(d2.meta).join(","));
console.log(d2.byId["k"].name, d2.byId["k"].id * 2);
console.log(d2.grid[0][1], d2.grid[1].length, d2.flags[0], !d2.flags[1]);
const xs2: number[] = JSON.parse("[5,6]");
console.log(xs2[0] + xs2[1]);
const m2: Record<string, number> = JSON.parse('{"x":1,"y":2}');
console.log(m2.x + m2.y, Object.keys(m2).length);
const rs2 = JSON.parse('[{"id":1,"name":"a"}]') as Row2[];
console.log(rs2[0].name, rs2.map(r => r.id).join());
