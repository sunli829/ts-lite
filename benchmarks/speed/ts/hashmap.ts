// Hash map insert, lookup, update, and delete on 50,000 string keys.
const n: number = 50000;
const keys: string[] = [];
for (let i: number = 0; i < n; i++) {
  keys.push("key_" + i);
}

const map = new Map<string, number>();
for (let i: number = 0; i < n; i++) {
  map.set(keys[i], i * 3);
}

let sum: number = 0;
for (let round: number = 0; round < 4; round++) {
  for (let i: number = 0; i < n; i++) {
    const k = keys[i];
    const v = map.get(k);
    if (v !== undefined) {
      const next: number = (v + round + 1) & 0x3fffffff;
      map.set(k, next);
      sum = (sum + next) & 0x3fffffff;
    }
  }
}

for (let i: number = 0; i < n; i += 3) {
  map.delete(keys[i]);
}

let remaining: number = 0;
for (let i: number = 0; i < n; i++) {
  if (map.has(keys[i])) {
    remaining++;
  }
}
print(`${map.size} ${remaining} ${sum}`);
