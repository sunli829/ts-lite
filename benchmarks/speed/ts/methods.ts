// Small methods: getters, a method calling them, and a method inherited
// but not overridden by a subclass.
class Vec2 {
  constructor(
    private x: number,
    private y: number,
  ) {}
  getX(): number {
    return this.x;
  }
  getY(): number {
    return this.y;
  }
  dot(o: Vec2): number {
    return this.getX() * o.getX() + this.getY() * o.getY();
  }
  scaled(k: number): number {
    return this.getX() * k + this.getY();
  }
}

class Tagged extends Vec2 {
  constructor(
    x: number,
    y: number,
    public tag: number,
  ) {
    super(x, y);
  }
}

function run(n: number): number {
  const a = new Vec2(1.5, 2.0);
  const b: Vec2 = new Tagged(0.5, 4.0, 7);
  let t = 0.0;
  for (let i: number = 0; i < n; i++) {
    t += a.dot(b) + b.scaled(0.25);
  }
  return t;
}

print("" + run(50000000));
