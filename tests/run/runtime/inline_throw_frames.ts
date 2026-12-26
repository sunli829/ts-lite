// Functions that throw on an error path are inlined; the error keeps the
// frames of the calls and goes to the caller's handler.
function check(x: number): number {
  if (x < 0) {
    throw new RangeError("negative: " + x);
  }
  return x * 2;
}
function twice(x: number): number {
  return check(x) + check(x - 1);
}
function sum(xs: number[]): number {
  let s = 0;
  for (let i = 0; i < xs.length; i++) {
    s += twice(xs[i]);
  }
  return s;
}
console.log(sum([1, 2, 3]));
try {
  console.log(sum([3, 0, 5]));
} catch (e) {
  console.log((e as Error).stack);
}
let caught = 0;
for (let i = -2; i < 3; i++) {
  try {
    caught += check(i);
  } catch (e) {
    if (e instanceof RangeError) caught += 100;
  }
}
console.log(caught);
const dv = new DataView(new ArrayBuffer(16));
dv.setFloat64(8, 1.5, true);
let t = 0;
for (let i = 0; i < 2; i++) t += dv.getFloat64(i * 8, true);
console.log(t);
try {
  dv.getFloat64(12);
} catch (e) {
  console.log((e as Error).message);
}
