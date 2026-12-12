class Point { x = 0; y = 0; label = ""; constructor() {} }
interface Opts { x: number; label: string }
const p = new Point();
const o: Opts = { x: 3, label: "a" };
const r = Object.assign(p, o, { y: 7 });
console.log(r === p, p.x, p.y, p.label);
const merged = Object.assign({ a: 1, b: "x" }, { b: "y" }, { c: true });
console.log(merged.a, merged.b, merged.c, JSON.stringify(merged));
const d: Record<string, number> = { k: 1 };
Object.assign(d, { m: 2 } as Record<string, number>);
console.log(JSON.stringify(d));
const a: any = JSON.parse('{"x": 9, "label": "z"}');
Object.assign(a, { y: 5 });
console.log(JSON.stringify(a));
const q = new Point();
Object.assign(q, JSON.parse('{"x": 4, "y": 6}'));
console.log(q.x, q.y);
const e: Record<string, number> = {};
Object.assign(e, { u: 1, v: 2 }, JSON.parse('{"w": 3}'));
console.log(JSON.stringify(e));
try {
  Object.assign(new Point(), d);
} catch (err) {
  console.log(err.name, err.message);
}
// String keys on `any`.
const j: any = JSON.parse('{"name": "n", "n": 2}');
const key = "name";
console.log(j[key], j["n"], j["missing"]);
j["extra"] = [1, 2];
console.log(JSON.stringify(j));
