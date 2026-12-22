// References held only by a native frame across an allocation must stay
// alive (run under gc_stress in the test modes).

class Cell {
  constructor(public v: number) {}
}
class Holder {
  constructor(public cell: Cell | null) {}
}

// Appending with `arr[arr.length] = x` may allocate (and collect) while
// `c` is reachable only from this frame.
function take(h: Holder, arr: number[]): Cell {
  const c = h.cell!;
  h.cell = null;
  arr[arr.length] = c.v;
  return c;
}

let sum: number = 0;
const arr: number[] = [];
for (let i: number = 0; i < 200; i++) {
  const c = take(new Holder(new Cell(i)), arr);
  sum += c.v;
}
print("" + sum + " " + arr.length);

// A small constructor that is inlined: its object is live across the
// allocations that follow.
class Pair {
  constructor(
    public a: Cell,
    public b: Cell,
  ) {}
}
function pairs(n: number): number {
  let t: number = 0;
  for (let i: number = 0; i < n; i++) {
    const p = new Pair(new Cell(i), new Cell(i * 2));
    const q = new Pair(p.b, new Cell(1));
    t += p.a.v + q.a.v + q.b.v;
  }
  return t;
}
print("" + pairs(300));
