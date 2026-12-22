// Short-lived non-escaping temporary objects in a hot loop (escape analysis / SRA).
class Vec2 {
  constructor(
    public x: number,
    public y: number,
  ) {}
}

function add(a: Vec2, b: Vec2): Vec2 {
  return new Vec2(a.x + b.x, a.y + b.y);
}

function scale(v: Vec2, k: number): Vec2 {
  return new Vec2(v.x * k, v.y * k);
}

function run(n: number): number {
  let acc = 0.0;
  for (let i: number = 0; i < n; i++) {
    const f = (i & 255);
    const a = new Vec2(f, f * 0.5);
    const b = new Vec2(1.25, 2.5);
    const c = scale(add(a, b), 0.5);
    acc += c.x + c.y;
  }
  return acc;
}

print(run(5000000).toFixed(2));
