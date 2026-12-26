// 500k live typed objects in an array + linked chain (measures per-object memory density).
class Record {
  constructor(
    public id: number,
    public flags: number,
    public x: number,
    public y: number,
    public next: Record | null,
  ) {}
}

const N: number = 500000;
const items: Record[] = [];
let prev: Record | null = null;
for (let i: number = 0; i < N; i++) {
  const r = new Record(i, i & 255, (i) * 0.5, (i) * 0.25, prev);
  items.push(r);
  prev = r;
}

let sum: number = 0;
for (let i: number = 0; i < items.length; i++) {
  const r = items[i];
  sum += (r.id) + (r.flags) + (r.x) + (r.y);
}
print(`${items.length} ${sum}`);
