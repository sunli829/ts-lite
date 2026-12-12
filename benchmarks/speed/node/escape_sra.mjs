import { performance } from "node:perf_hooks";

class Vec2 {
  constructor(x, y) {
    this.x = x;
    this.y = y;
  }
}

function add(a, b) {
  return new Vec2(a.x + b.x, a.y + b.y);
}

function scale(v, k) {
  return new Vec2(v.x * k, v.y * k);
}

function run(n) {
  let acc = 0.0;
  for (let i = 0; i < n; i++) {
    const f = i & 255;
    const a = new Vec2(f, f * 0.5);
    const b = new Vec2(1.25, 2.5);
    const c = scale(add(a, b), 0.5);
    acc += c.x + c.y;
  }
  return acc;
}

const t0 = performance.now();
console.log(run(5000000).toFixed(2));
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
