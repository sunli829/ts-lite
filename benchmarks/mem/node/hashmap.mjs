const N = 200000;
const m = new Map();
for (let i = 0; i < N; i++) {
  m.set("key_" + i + "_val", i);
}
let sum = 0n;
for (let i = 0; i < N; i++) {
  const v = m.get("key_" + i + "_val");
  if (v !== undefined) {
    sum += BigInt(v);
  }
}
console.log(`${m.size} ${sum}`);
