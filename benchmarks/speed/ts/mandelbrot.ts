// Floating point arithmetic in tight loops.
function mandelbrot(size: number): number {
  let count: number = 0;
  for (let y: number = 0; y < size; y++) {
    const ci = (2.0 * (y)) / (size) - 1.0;
    for (let x: number = 0; x < size; x++) {
      const cr = (2.0 * (x)) / (size) - 1.5;
      let zr = 0.0;
      let zi = 0.0;
      let i: number = 0;
      while (i < 50 && zr * zr + zi * zi <= 4.0) {
        const t = zr * zr - zi * zi + cr;
        zi = 2.0 * zr * zi + ci;
        zr = t;
        i++;
      }
      if (i == 50) {
        count++;
      }
    }
  }
  return count;
}

print("" + mandelbrot(1600));
