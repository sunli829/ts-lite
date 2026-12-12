// In-place Hoare quicksort on 200,000 deterministic pseudo-random integers.
function quicksort(arr: i32[], lo: i32, hi: i32): void {
  if (lo >= hi) {
    return;
  }
  const pivot: i32 = arr[(lo + hi) >> 1];
  let i: i32 = lo;
  let j: i32 = hi;
  while (i <= j) {
    while (arr[i] < pivot) i++;
    while (arr[j] > pivot) j--;
    if (i <= j) {
      const tmp: i32 = arr[i];
      arr[i] = arr[j];
      arr[j] = tmp;
      i++;
      j--;
    }
  }
  if (lo < j) quicksort(arr, lo, j);
  if (i < hi) quicksort(arr, i, hi);
}

const n: i32 = 200000;
const arr: i32[] = [];
let seed: i32 = 1234567;
for (let i: i32 = 0; i < n; i++) {
  seed = (seed * 1103515245 + 12345) & 0x7fffffff;
  arr.push(seed);
}
quicksort(arr, 0, n - 1);
let ok: i32 = 1;
for (let i: i32 = 1; i < n; i++) {
  if (arr[i - 1] > arr[i]) {
    ok = 0;
    break;
  }
}
print(`${ok} ${arr[0]} ${arr[n >> 1]} ${arr[n - 1]}`);
