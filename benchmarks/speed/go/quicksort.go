package main

import (
	"fmt"
	"os"
	"time"
)

func quicksort(arr []int32, lo, hi int32) {
	if lo >= hi {
		return
	}
	pivot := arr[(lo+hi)>>1]
	i, j := lo, hi
	for i <= j {
		for arr[i] < pivot {
			i++
		}
		for arr[j] > pivot {
			j--
		}
		if i <= j {
			arr[i], arr[j] = arr[j], arr[i]
			i++
			j--
		}
	}
	if lo < j {
		quicksort(arr, lo, j)
	}
	if i < hi {
		quicksort(arr, i, hi)
	}
}

func main() {
	start := time.Now()
	const n int32 = 200000
	arr := make([]int32, 0, n)
	seed := int32(1234567)
	for i := int32(0); i < n; i++ {
		seed = (seed*1103515245 + 12345) & 0x7fffffff
		arr = append(arr, seed)
	}
	quicksort(arr, 0, n-1)
	ok := 1
	for i := int32(1); i < n; i++ {
		if arr[i-1] > arr[i] {
			ok = 0
			break
		}
	}
	fmt.Printf("%d %d %d %d\n", ok, arr[0], arr[n>>1], arr[n-1])
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
