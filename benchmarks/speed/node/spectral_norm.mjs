import { performance } from "node:perf_hooks";

function a(i, j) {
  return 1.0 / ((((i + j) * (i + j + 1)) >> 1) + i + 1);
}

function mulAv(v, av, n) {
  for (let i = 0; i < n; i++) {
    let sum = 0.0;
    for (let j = 0; j < n; j++) {
      sum += a(i, j) * v[j];
    }
    av[i] = sum;
  }
}

function mulAtv(v, atv, n) {
  for (let i = 0; i < n; i++) {
    let sum = 0.0;
    for (let j = 0; j < n; j++) {
      sum += a(j, i) * v[j];
    }
    atv[i] = sum;
  }
}

function mulAtAv(v, out, tmp, n) {
  mulAv(v, tmp, n);
  mulAtv(tmp, out, n);
}

function spectralNorm(n) {
  const u = new Float64Array(n).fill(1.0);
  const v = new Float64Array(n);
  const tmp = new Float64Array(n);
  for (let i = 0; i < 10; i++) {
    mulAtAv(u, v, tmp, n);
    mulAtAv(v, u, tmp, n);
  }
  let vBv = 0.0;
  let vv = 0.0;
  for (let i = 0; i < n; i++) {
    vBv += u[i] * v[i];
    vv += v[i] * v[i];
  }
  return (vBv / vv) ** 0.5;
}

const t0 = performance.now();
console.log("" + spectralNorm(1000));
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
