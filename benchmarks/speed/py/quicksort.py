import sys
import time


def quicksort(arr, lo, hi):
    if lo >= hi:
        return
    pivot = arr[(lo + hi) >> 1]
    i = lo
    j = hi
    while i <= j:
        while arr[i] < pivot:
            i += 1
        while arr[j] > pivot:
            j -= 1
        if i <= j:
            arr[i], arr[j] = arr[j], arr[i]
            i += 1
            j -= 1
    if lo < j:
        quicksort(arr, lo, j)
    if i < hi:
        quicksort(arr, i, hi)


def main():
    t0 = time.perf_counter()
    n = 200000
    arr = []
    seed = 1234567
    for _ in range(n):
        seed = (seed * 1103515245 + 12345) & 0x7FFFFFFF
        arr.append(seed)
    quicksort(arr, 0, n - 1)
    ok = 1
    for i in range(1, n):
        if arr[i - 1] > arr[i]:
            ok = 0
            break
    print(f"{ok} {arr[0]} {arr[n >> 1]} {arr[n - 1]}")
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
