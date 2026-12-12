import { performance } from "node:perf_hooks";

const t0 = performance.now();
const n = 50000;
const keys = [];
for (let i = 0; i < n; i++) {
  keys.push("key_" + i);
}

const map = new Map();
for (let i = 0; i < n; i++) {
  map.set(keys[i], i * 3);
}

let sum = 0;
for (let round = 0; round < 4; round++) {
  for (let i = 0; i < n; i++) {
    const k = keys[i];
    const v = map.get(k);
    if (v !== undefined) {
      const next = (v + round + 1) & 0x3fffffff;
      map.set(k, next);
      sum = (sum + next) & 0x3fffffff;
    }
  }
}

for (let i = 0; i < n; i += 3) {
  map.delete(keys[i]);
}

let remaining = 0;
for (let i = 0; i < n; i++) {
  if (map.has(keys[i])) {
    remaining++;
  }
}
console.log(`${map.size} ${remaining} ${sum}`);
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
