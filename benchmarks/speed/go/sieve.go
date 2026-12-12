package main

import (
	"fmt"
	"os"
	"time"
)

func sieve(n int32) int32 {
	flags := []uint8{}
	for i := int32(0); i <= n; i++ {
		flags = append(flags, 1)
	}
	count := int32(0)
	for i := int32(2); i <= n; i++ {
		if flags[i] == 1 {
			count++
			for j := i * 2; j <= n; j += i {
				flags[j] = 0
			}
		}
	}
	return count
}

func main() {
	start := time.Now()
	fmt.Println(sieve(20000000))
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
