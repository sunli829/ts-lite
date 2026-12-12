import { performance } from "node:perf_hooks";

class Vec2 {
  constructor(x, y) {
    this.x = x;
    this.y = y;
  }
  getX() {
    return this.x;
  }
  getY() {
    return this.y;
  }
  dot(o) {
    return this.getX() * o.getX() + this.getY() * o.getY();
  }
  scaled(k) {
    return this.getX() * k + this.getY();
  }
}

class Tagged extends Vec2 {
  constructor(x, y, tag) {
    super(x, y);
    this.tag = tag;
  }
}

function run(n) {
  const a = new Vec2(1.5, 2.0);
  const b = new Tagged(0.5, 4.0, 7);
  let t = 0.0;
  for (let i = 0; i < n; i++) {
    t += a.dot(b) + b.scaled(0.25);
  }
  return t;
}

const t0 = performance.now();
console.log("" + run(50000000));
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
