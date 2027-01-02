// Iterating, spreading and copying maps and sets, also while they change.
const many = (n: number): Map<string, number> => {
  const m = new Map<string, number>();
  for (let i = 0; i < n; i++) m.set("k" + i, i);
  return m;
};

for (const n of [0, 3, 8, 9, 40]) {
  const m = many(n);
  console.log(n, m.size, [...m.keys()].join(), [...m.values()].join(), [...m].length, [...m.entries()].length);
  m.delete("k1");
  m.delete("k7");
  m.set("new", -1);
  console.log([...m.keys()].join(), [...m.values()].join(), JSON.stringify([...m].slice(0, 3)));
  const copy = new Map(m);
  copy.set("k0", 100);
  console.log(copy.size, m.get("k0"), copy.get("k0"), copy.has("k7"), copy.get("new"));
  m.clear();
  console.log([...m.values()].length, [...new Set(m.keys())].length);
}

// While it changes.
{
  const m = many(12);
  const seen: string[] = [];
  for (const [k, v] of m) {
    seen.push(k + "=" + v);
    if (v === 2) m.delete("k3");
    if (v === 4) m.delete("k4");
    if (v === 5) m.set("late", 99);
    if (v === 6) for (let i = 0; i < 6; i++) m.delete("k" + i);
  }
  console.log(seen.join(" "), m.size);
  const big = many(100);
  let count = 0;
  for (const k of big.keys()) {
    count++;
    if (count === 10) for (let i = 0; i < 90; i++) big.delete("k" + i);
  }
  console.log(count, big.size);
  const emptied = many(20);
  for (const k of emptied.keys()) {
    emptied.clear();
    if (k === "k0") emptied.set("again", 1);
  }
  console.log(emptied.size);
}

// Iterators used in part.
{
  const m = many(10);
  const it = m.values();
  console.log(it.next(), it.next());
  m.delete("k2");
  console.log([...it].join());
  console.log(it.next(), [...it].length);
  const keys = m.keys();
  for (const k of keys) if (k === "k4") break;
  console.log([...keys].join());
  const entries = m.entries();
  entries.next();
  console.log(JSON.stringify([...entries].slice(0, 2)), entries.next().done);
  const [first, second] = new Set([5, 6, 7]);
  console.log(first, second, Object.prototype.toString.call(m.keys()), Object.prototype.toString.call(new Set([1]).values()));
}

// Keys of every kind, in maps with and without a table.
for (const pad of [0, 20]) {
  const numbers = new Map<number | undefined, string>();
  for (let i = 0; i < pad; i++) numbers.set(1000 + i, "pad");
  numbers.set(NaN, "NaN").set(undefined, "undefined").set(-0, "zero").set(1.5, "x");
  console.log(numbers.get(NaN), numbers.get(undefined), numbers.get(0), numbers.get(1.5), numbers.size);
  console.log(numbers.delete(NaN), numbers.has(NaN), numbers.has(undefined), Object.is([...numbers.keys()].at(-2), 0));
  const o = { a: 1 };
  const f = (): number => 1;
  const mixed = new Map<unknown, string>();
  for (let i = 0; i < pad; i++) mixed.set("pad" + i, "pad");
  mixed.set("1", "text").set(1, "number").set(true, "true").set(null, "null").set(undefined, "undefined");
  mixed.set(o, "object").set(f, "function").set(NaN, "NaN").set(false, "false");
  for (const k of ["1", 1, true, null, undefined, o, f, NaN, false, { a: 1 }, 2, "x"]) console.log(String(mixed.get(k)));
  const flags = new Set<boolean>([true, false, true]);
  const few = new Set<string | number>(["a", 1, "a", 1, "1"]);
  console.log(flags.size, flags.has(false), few.size, [...few].join());
}

// Sets of arrays with the same elements several times.
{
  const words: string[] = [];
  const nums: number[] = [];
  const objects: { i: number }[] = [];
  for (let i = 0; i < 300; i++) {
    words.push("w" + (i % 37));
    nums.push(i % 5 === 0 ? NaN : i % 7 === 0 ? -0 : i % 41);
    objects.push(i > 50 ? objects[i % 50] : { i });
  }
  const ws = new Set(words);
  const ns = new Set(nums);
  const os = new Set(objects);
  console.log(ws.size, [...ws].slice(0, 4).join(), ns.size, ns.has(NaN), ns.has(0), [...ns].some((x) => Object.is(x, -0)), os.size);
  ws.delete("w3");
  ws.add("w3");
  console.log([...ws].at(-1), [...new Set([...ws, "z"])].length, Array.from(ws).length, Array.from(ns, (x) => x + 1).length);
  const arr: unknown[] = [...ws, ...ns.values(), ...many(2)];
  console.log(arr.length);
}

// Weak ones.
{
  const keys = Array.from({ length: 50 }, (_, i) => ({ i }));
  const w = new WeakMap<object, number>();
  const s = new WeakSet<object>();
  for (const k of keys) {
    w.set(k, k.i);
    if (k.i % 2) s.add(k);
  }
  w.delete(keys[3]);
  w.set(keys[4], 44);
  let sum = 0;
  for (const k of keys) sum += (w.get(k) ?? 1000) + (s.has(k) ? 1 : 0);
  console.log(sum, w.has(keys[3]), w.has({ i: 1 }), s.has(keys[2]));
}
{
  // Functions are keys of a WeakMap by what they are, not by their value.
  function named(): void {}
  const weak = new WeakMap<object, string>();
  const held = (n: number) => () => n;
  const [one, two] = [held(1), held(2)];
  weak.set(named, "named").set(one, "one").set(two, "two");
  const members = new WeakSet<object>([named, one]);
  console.log(weak.get(named), weak.get(one), weak.get(two), weak.has(held(1)));
  console.log(members.has(named), members.has(one), members.has(two), weak.delete(named), weak.has(named));
}
