// In-place Hoare quicksort on 200,000 deterministic pseudo-random integers.
function quicksort(arr: number[], lo: number, hi: number): void {
  if (lo >= hi) {
    return;
  }
  const pivot: number = arr[(lo + hi) >> 1];
  let i: number = lo;
  let j: number = hi;
  while (i <= j) {
    while (arr[i] < pivot) i++;
    while (arr[j] > pivot) j--;
    if (i <= j) {
      const tmp: number = arr[i];
      arr[i] = arr[j];
      arr[j] = tmp;
      i++;
      j--;
    }
  }
  if (lo < j) quicksort(arr, lo, j);
  if (i < hi) quicksort(arr, i, hi);
}

const n: number = 200000;
const arr: number[] = [];
let seed: number = 1234567;
for (let i: number = 0; i < n; i++) {
  seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff;
  arr.push(seed);
}
quicksort(arr, 0, n - 1);
let ok: number = 1;
for (let i: number = 1; i < n; i++) {
  if (arr[i - 1] > arr[i]) {
    ok = 0;
    break;
  }
}
print(`${ok} ${arr[0]} ${arr[n >> 1]} ${arr[n - 1]}`);
