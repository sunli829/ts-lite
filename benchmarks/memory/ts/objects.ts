// 500k live typed objects in an array + linked chain (measures per-object memory density).
class Record {
  constructor(
    public id: i32,
    public flags: i32,
    public x: f64,
    public y: f64,
    public next: Record | null,
  ) {}
}

const N: i32 = 500000;
const items: Record[] = [];
let prev: Record | null = null;
for (let i: i32 = 0; i < N; i++) {
  const r = new Record(i, i & 255, f64(i) * 0.5, f64(i) * 0.25, prev);
  items.push(r);
  prev = r;
}

let sum: i64 = 0;
for (let i: i32 = 0; i < items.length; i++) {
  const r = items[i];
  sum += i64(r.id) + i64(r.flags) + i64(r.x) + i64(r.y);
}
print(`${items.length} ${sum}`);
