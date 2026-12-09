// Floating point arrays and small function calls.
function a(i: i32, j: i32): number {
  return 1.0 / f64(((i + j) * (i + j + 1)) / 2 + i + 1);
}

function mulAv(v: number[], av: number[], n: i32): void {
  for (let i: i32 = 0; i < n; i++) {
    let sum = 0.0;
    for (let j: i32 = 0; j < n; j++) {
      sum += a(i, j) * v[j];
    }
    av[i] = sum;
  }
}

function mulAtv(v: number[], atv: number[], n: i32): void {
  for (let i: i32 = 0; i < n; i++) {
    let sum = 0.0;
    for (let j: i32 = 0; j < n; j++) {
      sum += a(j, i) * v[j];
    }
    atv[i] = sum;
  }
}

function mulAtAv(v: number[], out: number[], tmp: number[], n: i32): void {
  mulAv(v, tmp, n);
  mulAtv(tmp, out, n);
}

function spectralNorm(n: i32): number {
  const u: number[] = [];
  const v: number[] = [];
  const tmp: number[] = [];
  for (let i: i32 = 0; i < n; i++) {
    u.push(1.0);
    v.push(0.0);
    tmp.push(0.0);
  }
  for (let i: i32 = 0; i < 10; i++) {
    mulAtAv(u, v, tmp, n);
    mulAtAv(v, u, tmp, n);
  }
  let vBv = 0.0;
  let vv = 0.0;
  for (let i: i32 = 0; i < n; i++) {
    vBv += u[i] * v[i];
    vv += v[i] * v[i];
  }
  return (vBv / vv) ** 0.5;
}

print("" + spectralNorm(1000));
