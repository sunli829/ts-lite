// Map and Set (standard library S4).

const m = new Map<string, number>();
m.set("a", 1).set("b", 2).set("c", 3);
m.set("a", 10);
print("" + m.size + " " + m.get("a") + " " + m.get("zz") + " " + m.has("b") + " " + m.delete("b") + " " + m.delete("b"));
m.set("b", 20);
let order = "";
for (const [k, v] of m) order += k + "=" + v + " ";
print(order);
let keys = "";
for (const k of m.keys()) keys += k;
let total = 0;
for (const v of m.values()) total += v;
m.forEach((v, k) => {
  keys += "|" + k + v;
});
print(keys + " " + total);

// Many entries, deletions and growth.
const big = new Map<number, string>();
for (let i = 0; i < 1000; i++) big.set(i, "v" + i);
for (let i = 0; i < 1000; i += 2) big.delete(i);
let ok = true;
for (let i = 0; i < 1000; i++) {
  if (big.has(i) !== (i % 2 === 1)) ok = false;
}
big.set(0.5, "half");
print("" + big.size + " " + ok + " " + big.get(999) + " " + big.get(0.5) + " " + big.get(-0));

// Object keys are compared by identity.
class Pt {
  constructor(public x: number) {}
}
const p1 = new Pt(1);
const p2 = new Pt(1);
const byObj = new Map<Pt, string>([[p1, "first"]]);
byObj.set(p2, "second");
print("" + byObj.size + " " + byObj.get(p1) + " " + byObj.get(p2) + " " + byObj.get(new Pt(1)));

// Union keys: by value.
const mixed = new Map<string | number, boolean>();
mixed.set("1", true).set(1, false).set(1.0, true);
print("" + mixed.size + " " + mixed.get(1) + " " + mixed.get("1"));

// Sets.
const s = new Set<number>([3, 1, 3, NaN, NaN, 0, -0]);
print("" + s.size + " " + s.has(NaN) + " " + s.has(-0) + " " + s.has(2));
s.add(2).add(3);
s.delete(1);
let items = "";
for (const x of s) items += x + ",";
print(items);
const words = new Set<string>();
for (const w of "the cat the hat".split(" ")) words.add(w);
let ws = "";
words.forEach((w) => {
  ws += w + " ";
});
print(ws + words.size);
words.clear();
print("" + words.size + " " + words.has("cat"));
