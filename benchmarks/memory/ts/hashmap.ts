// 200k string-keyed Map entries (measures hash table & string memory footprint).
const N: i32 = 200000;
const m = new Map<string, i32>();
for (let i: i32 = 0; i < N; i++) {
  m.set("key_" + i + "_val", i);
}
let sum: i64 = 0;
for (let i: i32 = 0; i < N; i++) {
  const v = m.get("key_" + i + "_val");
  if (v !== undefined) {
    sum += i64(v);
  }
}
print(`${m.size} ${sum}`);
