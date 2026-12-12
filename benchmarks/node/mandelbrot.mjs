import { performance } from "node:perf_hooks";

function mandelbrot(size) {
  let count = 0;
  for (let y = 0; y < size; y++) {
    const ci = (2.0 * y) / size - 1.0;
    for (let x = 0; x < size; x++) {
      const cr = (2.0 * x) / size - 1.5;
      let zr = 0.0;
      let zi = 0.0;
      let i = 0;
      while (i < 50 && zr * zr + zi * zi <= 4.0) {
        const t = zr * zr - zi * zi + cr;
        zi = 2.0 * zr * zi + ci;
        zr = t;
        i++;
      }
      if (i === 50) {
        count++;
      }
    }
  }
  return count;
}

const t0 = performance.now();
console.log("" + mandelbrot(1600));
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
