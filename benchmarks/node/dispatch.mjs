import { performance } from "node:perf_hooks";

class Rect {
  constructor(w, h) {
    this.w = w;
    this.h = h;
  }
  area() {
    return this.w * this.h;
  }
}

class Circle {
  constructor(r) {
    this.r = r;
  }
  area() {
    return 3.0 * this.r * this.r;
  }
}

function total(shapes, rounds) {
  let t = 0.0;
  for (let k = 0; k < rounds; k++) {
    for (const s of shapes) {
      t += s.area();
    }
  }
  return t;
}

function compose(f, g) {
  return (x) => g(f(x));
}

function closures(n) {
  const inc = (x) => (x + 1) | 0;
  const mask = (x) => ((x * 3) & 1023) | 0;
  const h = compose(inc, mask);
  let acc = 0;
  for (let i = 0; i < n; i++) {
    acc = h((acc + i) | 0);
  }
  return acc;
}

const t0 = performance.now();
const shapes = [];
for (let i = 0; i < 100; i++) {
  if (i % 2 === 0) {
    shapes.push(new Rect(i, 2.0));
  } else {
    shapes.push(new Circle(i));
  }
}
console.log("" + total(shapes, 100000));
console.log("" + closures(10000000));
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
