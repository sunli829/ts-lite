// 200k string-keyed Map entries (measures hash table & string memory footprint).
const N: number = 200000;
const m = new Map<string, number>();
for (let i: number = 0; i < N; i++) {
  m.set("key_" + i + "_val", i);
}
let sum: number = 0;
for (let i: number = 0; i < N; i++) {
  const v = m.get("key_" + i + "_val");
  if (v !== undefined) {
    sum += (v);
  }
}
print(`${m.size} ${sum}`);
