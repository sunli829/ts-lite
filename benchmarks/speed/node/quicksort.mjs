import { performance } from "node:perf_hooks";

function quicksort(arr, lo, hi) {
  if (lo >= hi) {
    return;
  }
  const pivot = arr[(lo + hi) >> 1];
  let i = lo;
  let j = hi;
  while (i <= j) {
    while (arr[i] < pivot) i++;
    while (arr[j] > pivot) j--;
    if (i <= j) {
      const tmp = arr[i];
      arr[i] = arr[j];
      arr[j] = tmp;
      i++;
      j--;
    }
  }
  if (lo < j) quicksort(arr, lo, j);
  if (i < hi) quicksort(arr, i, hi);
}

const t0 = performance.now();
const n = 200000;
const arr = new Int32Array(n);
let seed = 1234567;
for (let i = 0; i < n; i++) {
  seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff;
  arr[i] = seed;
}
quicksort(arr, 0, n - 1);
let ok = 1;
for (let i = 1; i < n; i++) {
  if (arr[i - 1] > arr[i]) {
    ok = 0;
    break;
  }
}
console.log(`${ok} ${arr[0]} ${arr[n >> 1]} ${arr[n - 1]}`);
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
